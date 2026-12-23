import enum
import json
import math
import os
import re
import select
import shutil
import subprocess
import sys
import tempfile
import urllib.parse
from collections.abc import Callable, Iterable, Sequence
from pathlib import Path
from typing import Any, Literal

Arch = Literal["x86_64", "aarch64"]


class Labels(enum.Enum):
    """The worker labels a pipeline picks its workers by. Declare them once per pipedef, as a
    subclass with one member per label:

        class Label(Labels):
            x86 = "x86"
            arm = "arm"

    Then `@task(labels=[Label.arm])` runs the task on whichever connected worker has every label
    it lists (the boss picks one at random), and the IDE flags a label the pipedef did not declare
    (`Label.amr`). Each worker has the label of its architecture: x86 or arm. A task can instead
    name one worker by url.
    """


class Artifact:
    """A `docker save` tarball that a task of an earlier stage published with artifact(), as the
    image of a stage, a task or a Sandbox:

        @task(image=Artifact(Build.app_image, "app.tar"))

    The worker fetches it from the boss and loads it, once for each content: a tarball rebuilt with
    other contents is loaded anew.
    """

    def __init__(self, task: Callable[[], None], name: str):
        self.task = task
        self.name = name


class Sandbox:
    """A container or VM that tasks in several stages share, declared once at the top of the
    pipedef:

        DEBIAN = Sandbox(
            labels=[Label.x86],
            vm="https://cloud.debian.org/images/cloud/trixie/latest/debian-13-genericcloud-amd64.qcow2",
        )

    Then `@task(sandbox=DEBIAN)` runs a task in it. The boss starts it when the first stage that
    uses it comes up, and stops it once the last stage that uses it is over (or the run fails or is
    cancelled), so what one stage does to it, the next one finds: install a package in one stage,
    reboot in the next, check it in the one after. Tasks of one stage that share a sandbox run one
    at a time, in the order they are defined; different sandboxes run at the same time. It takes a
    `worker` url or `labels`, and an `image` or a `vm` (with `arch`, as in task()). The vm url is
    the image's own, not the boss. An Artifact image comes from a stage before the first that uses
    the Sandbox.
    """

    def __init__(
        self,
        worker: str | None = None,
        image: str | Artifact | None = None,
        vm: str | None = None,
        arch: Arch | None = None,
        labels: Sequence[Labels] = (),
    ):
        _one_place("a Sandbox", worker, labels, image, vm, arch)
        if image is None and vm is None:
            raise ValueError("a Sandbox is an image or a vm: give it one of them")
        if worker is None and not labels:
            raise ValueError(
                "a Sandbox names its worker or picks one by labels: give it one"
            )
        self.worker = worker
        self.image = image
        self.vm = vm
        self.arch = arch
        self.labels = labels


# Where run() and copy() send things. The glue script sets this before calling a task:
#   {"kind": "container", "id": "<docker container name>", "commands": "<its commands fifo>",
#    "caches": "<the worker's caches, mounted at /.bettertest-caches in the container>"}
#   {"kind": "vm", "reboot": "<url>", "ssh": "<the worker's ssh>", "scp": "<and scp>",
#    "options": "<what both are given, key and port too>"}
#   None when the task has no sandbox
_target: dict | None = None

# Where this task's secrets are, as its commands see the file, set by the glue script. None for a
# task that declares none.
_secrets_file: str | None = None

# This task's files, set by the glue script. None while parsing.
#   dir: the task's, with outputs/ (artifact() copies there, and the boss gets it all) and inputs/
#   (where get_artifact() and get_artifact_this_run() save what they fetch).
#   boss, run: whose artifacts to fetch from where. None outside any run (dispatch).
_files: dict | None = None


LATEST = "latest"
"""get_artifact(run=LATEST): the newest run in which the task passed and published the artifact."""

# Where playwright() keeps the report among the task's files: the task's page's, not an artifact.
PLAYWRIGHT_REPORT = "playwright-report"

# Artifact names end up in file paths and URLs. The boss checks the same rule.
_ARTIFACT_NAME = re.compile(r"[A-Za-z0-9_\-][A-Za-z0-9_.\-]*")


def _one_place(
    who: str,
    worker: str | None,
    labels: Sequence,
    image: str | Artifact | None,
    vm: str | None,
    arch: Arch | None,
) -> None:
    """Refuses a task, a stage or a Sandbox that says two things about where it runs, or an arch
    without a vm."""
    if image is not None and vm is not None:
        raise ValueError(f"{who} gets an image or a vm, not both")
    if worker is not None and labels:
        raise ValueError(f"{who} names its worker or picks one by labels, not both")
    if arch is not None and vm is None:
        raise ValueError(f"{who}: arch is the architecture of a vm: give it a vm too")


def task(
    worker: str | None = None,
    image: str | Artifact | None = None,
    vm: str | None = None,
    arch: Arch | None = None,
    timeout: float | None = None,
    labels: Sequence[Labels] = (),
    sandbox: Sandbox | None = None,
    needs: Sequence[Callable[[], None]] = (),
    secrets: Sequence[str] = (),
    disabled: bool = False,
):
    """Mark a Stage method as a task.

    The task runs on `worker` (its url), or on whichever connected worker has every one of `labels`
    (see Labels). With labels and no url, the boss picks one of those at random. `image` gives the
    task its own docker container (an image name, the URL of a `docker save` tarball, or an Artifact
    of an earlier stage), `vm` its own virtual machine (a URL to a qcow2 image, the image's own).
    run() executes commands inside it. With neither, the task body still runs on the
    worker, but run() is unavailable.

    `arch` is the vm's architecture: the worker's own when left out, which it runs at full speed
    (kvm), or another, which it emulates, slowly.

    In a stage that declares a sandbox (see Stage), leave out worker, labels, image, vm and arch:
    the task runs where the stage's sandbox does. `sandbox` runs it in a Sandbox that tasks of
    other stages share too (see Sandbox), instead of all of those.

    `timeout` is how many seconds the task body may take. Once they are up, the task is killed,
    along with everything it started, and fails. Starting its sandbox does not count.

    `needs` lists tasks of earlier stages, like Build.backend, that this task needs. It still runs
    in its own stage, but once an earlier stage has failed it runs if every task it needs passed,
    rather than being skipped with the rest. If any of them failed or was skipped, it is skipped.

    `secrets` names secrets the boss keeps (its Secrets page) that the task gets, besides its
    stage's (see Stage). Their values are in a read-only YAML file of the task's own, `NAME: "value"`
    a line, under /run/secrets in its container or vm, or on the worker for a task without a
    sandbox; BETTERTEST_SECRETS names it for the task body and run()'s commands. The boss masks the
    values in the task's log. A secret the boss does not have fails the task, naming it.

    `disabled` keeps the task out of a normal run: New Run, a webhook, a restart of the run or of
    its stage. The boss skips it at once, without a worker, and the skip does not fail the stage
    or the run. Restart Task on that task runs it, with its secrets, artifacts and logs.
    """
    _one_place("a task", worker, labels, image, vm, arch)
    if sandbox is not None and (labels or (worker, image, vm, arch) != (None,) * 4):
        raise ValueError(
            "a task in a Sandbox runs where the Sandbox is: leave out worker, labels, image, vm"
            " and arch"
        )
    # Infinity is no JSON, and would not parse: no timeout is None.
    if timeout is not None and (
        isinstance(timeout, bool)
        or not isinstance(timeout, int | float)
        or not 0 < timeout < math.inf
    ):
        raise ValueError(
            f"timeout is a finite number of seconds above 0, not {timeout!r}"
        )
    if not isinstance(disabled, bool):
        raise ValueError(f"disabled is True or False, not {disabled!r}")

    def decorator(fn: Callable[[], None]):
        fn.bettertest_task = {  # ty: ignore[missing-attribute]
            "worker": worker,
            "labels": labels,
            "image": image,
            "vm": vm,
            "arch": arch,
            "timeout": timeout,
            "sandbox": sandbox,
            "needs": needs,
            "secrets": secrets,
            "disabled": disabled,
        }
        return staticmethod(fn)

    return decorator


class Stage:
    """A step of the pipeline: every task that can run at that point.

    Stages run one at a time, top to bottom, in the order they are defined. Once one fails, the
    ones below it are skipped. A stage is not a group of related tasks: put each task in the
    earliest stage after everything it needs, so that it runs as soon as it can.

    By default a stage's tasks run at the same time, each in its own sandbox. Set `worker` (or
    `labels`) and an `image` or `vm` on the stage instead, and its tasks share that one sandbox
    and run one at a time, in order, so each task can build on what the one before it did. Set
    `parallel = True` as well, and they share the sandbox but run at the same time: for small
    tasks, where starting a sandbox each would take longer than the tasks. A `worker` or `labels`
    without a sandbox is where the stage's tasks run unless they say otherwise. `secrets` names
    secrets every task of the stage gets (see task()).
    """

    worker: str | None = None
    labels: Sequence[Labels] = ()
    image: str | Artifact | None = None
    vm: str | None = None
    arch: Arch | None = None
    parallel: bool = False
    secrets: Sequence[str] = ()


def _sandbox_json(
    who: str,
    owner: "type[Stage] | Sandbox",
    earlier: set[tuple[str, str]],
    parallel: bool,
) -> dict:
    """A stage's own sandbox, or one of the pipeline's, as parse dumps it."""
    return {
        "worker": owner.worker,
        "labels": _label_values(who, owner.labels),
        "image": _image(who, owner.image, earlier),
        "vm": owner.vm,
        "arch": owner.arch,
        "parallel": parallel,
    }


def _label_values(owner: str, labels: Sequence[Labels]) -> list[str]:
    """The labels as workers know them. Only members of the pipedef's Labels class will do, so a
    label is always one the pipedef declared."""
    values = []
    for label in _listed(f"{owner}: labels", labels):
        if not isinstance(label, Labels):
            raise TypeError(
                f"{owner}: labels are members of the pipedef's Labels class, like Label.arm,"
                f" not {label!r}"
            )
        if not isinstance(label.value, str) or not _ARTIFACT_NAME.fullmatch(
            label.value
        ):
            raise ValueError(
                f"{label!r}: a label is a string of letters, digits, '.', '-' and '_'"
            )
        values.append(label.value)
    return values


def dump_json(pipedef: dict[str, Any]) -> str:
    """The pipeline the pipedef (its module's namespace) defines, as JSON for the boss."""
    # The name of each Sandbox the pipedef declares, by id: the name it is assigned to.
    sandbox_names: dict[int, str] = {}
    for name, value in pipedef.items():
        if isinstance(value, Sandbox):
            if id(value) in sandbox_names:
                raise ValueError(
                    f"Sandbox {sandbox_names[id(value)]} is also called {name}: give it one name"
                )
            sandbox_names[id(value)] = name
    used: dict[str, dict] = {}
    declared = Labels.__subclasses__()
    if len(declared) > 1:
        names = ", ".join(c.__name__ for c in declared)
        raise ValueError(
            f"a pipedef declares its labels in one Labels class, not in {names}"
        )
    stages = []
    # The tasks of the stages so far, which later tasks may need.
    earlier: set[tuple[str, str]] = set()
    for stage in Stage.__subclasses__():
        name = stage.__name__
        # Only Stage's own subclasses are stages: one of a stage would be left out, unseen.
        children = stage.__subclasses__()
        if children:
            raise ValueError(
                f"stage {children[0].__name__} subclasses stage {name}: a stage subclasses Stage"
                " itself (share settings through a variable, like LABELS = [Label.x86])"
            )
        # Tasks run by the name: a stage defined again replaces the first.
        if pipedef.get(name) is not stage:
            continue
        # A task may be called after; an `after = ...` attribute is an ordering scheme, refused.
        if "after" in stage.__dict__ and not isinstance(
            stage.__dict__["after"], staticmethod
        ):
            raise ValueError(
                f"stage {name} sets `after`: stages run in the order they are defined instead"
            )
        shared = stage.image is not None or stage.vm is not None
        stage_labels = _label_values(f"stage {name}", stage.labels)
        stage_secrets = _secrets(f"stage {name}", stage.secrets)
        _one_place(
            f"stage {name}",
            stage.worker,
            stage_labels,
            stage.image,
            stage.vm,
            stage.arch,
        )
        if shared and stage.worker is None and not stage_labels:
            raise ValueError(
                f"stage {name} has a sandbox, so it needs a worker or labels"
            )
        if stage.parallel and not shared:
            raise ValueError(
                f"stage {name} sets parallel, which is for tasks that share the stage's sandbox:"
                " give the stage an image or a vm (the tasks of other stages run at the same"
                " time anyway)"
            )
        sandbox = None
        if shared:
            sandbox = _sandbox_json(f"stage {name}", stage, earlier, stage.parallel)

        tasks: list[dict[str, Any]] = []
        for task_name, obj in stage.__dict__.items():
            own = getattr(getattr(obj, "__func__", None), "bettertest_task", None)
            if own is None:
                continue
            spanning = own["sandbox"]
            places = ("worker", "labels", "image", "vm", "arch", "sandbox")
            if shared and any(own[place] for place in places):
                raise ValueError(
                    f"{name}.{task_name} runs in its stage's sandbox: use @task()"
                )
            sandbox_name = sandbox_names.get(id(spanning))
            if spanning is not None:
                if sandbox_name is None:
                    raise ValueError(
                        f"{name}.{task_name}: its Sandbox is not one the pipedef declares at its"
                        " top level, like DEBIAN = Sandbox(...)"
                    )
                # Its image comes from a stage before the first that uses it, which starts it.
                if sandbox_name not in used:
                    who = f"Sandbox {sandbox_name}"
                    used[sandbox_name] = _sandbox_json(who, spanning, earlier, False)
            worker = own["worker"]
            labels = _label_values(f"{name}.{task_name}", own["labels"])
            if worker is None and not labels and spanning is None:
                worker, labels = stage.worker, stage_labels
                if worker is None and not labels:
                    raise ValueError(f"{name}.{task_name} needs a worker or labels")
            secrets = _secrets(f"{name}.{task_name}", own["secrets"])
            tasks.append(
                {
                    "name": task_name,
                    "worker": worker,
                    "labels": labels,
                    "image": _image(f"{name}.{task_name}", own["image"], earlier),
                    "vm": own["vm"],
                    "arch": own["arch"],
                    "timeout": own["timeout"],
                    "sandbox": sandbox_name,
                    "needs": _needs(f"{name}.{task_name}", own["needs"], earlier),
                    # The stage's first, each once.
                    "secrets": list(dict.fromkeys([*stage_secrets, *secrets])),
                    "disabled": own["disabled"],
                }
            )
        earlier.update((name, t["name"]) for t in tasks)
        stages.append({"name": name, "sandbox": sandbox, "tasks": tasks})
    unused = sorted(set(sandbox_names.values()) - set(used))
    if unused:
        raise ValueError(f"no task runs in Sandbox {', '.join(unused)}")
    return json.dumps({"stages": stages, "sandboxes": used})


# What a secret's name is: the boss checks the same rule.
_SECRET_NAME = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")


def _secrets(owner: str, names: Sequence[str]) -> tuple[str, ...]:
    """The secrets `owner` names, each a name the boss could have."""
    names = _listed(f"{owner}: secrets", names)
    for name in names:
        if not isinstance(name, str) or not _SECRET_NAME.fullmatch(name):
            raise ValueError(
                f"{owner}: {name!r} is not a secret's name, which is letters, digits and '_',"
                " not starting with a digit"
            )
    return names


def _listed(what: str, value: Iterable) -> tuple:
    """`value`, a list of what `what` says. A string is refused rather than read as its letters
    (secrets="TOKEN" asked for secrets T, O, K, E and N), and a lone label or task as no list."""
    if isinstance(value, str) or not isinstance(value, Iterable):
        raise TypeError(f"{what} is a list, not {value!r}: [{value!r}] for one")
    return tuple(value)


def _needs(
    owner: str, needs: Sequence[Callable[[], None]], earlier: set[tuple[str, str]]
) -> list[tuple[str, str]]:
    """The stage and name of each task `owner` needs. Only tasks of earlier stages will do: the
    stages run in the order they are defined."""
    named = []
    for needed in _listed(f"{owner}: needs", needs):
        found = _earlier_task(needed, earlier)
        if found is None:
            raise ValueError(
                f"{owner} needs {_qualname(needed)!r}: needs lists tasks of earlier stages, like"
                " Build.backend"
            )
        named.append(found)
    return named


def _image(
    owner: str, image: str | Artifact | None, earlier: set[tuple[str, str]]
) -> str | dict | None:
    """`owner`'s image as parse dumps it: a name or url as it is, an Artifact as the stage, task
    and name of a task of an earlier stage, which publishes it before `owner` starts."""
    if not isinstance(image, Artifact):
        return image
    name = image.name
    _artifact_name(owner, name)
    found = _earlier_task(image.task, earlier)
    if found is None:
        raise ValueError(
            f"{owner}'s image is artifact {name} of {_qualname(image.task)!r}: it comes from a"
            " task of an earlier stage, like Build.image, which publishes it first"
        )
    stage, task_name = found
    return {"stage": stage, "task": task_name, "name": name}


def _artifact_name(owner: str, name: Any) -> None:
    """Refuses a `name` that no artifact could have."""
    if not isinstance(name, str) or not _ARTIFACT_NAME.fullmatch(name):
        raise ValueError(
            f"{owner}: {name!r} is not an artifact name, which is letters, digits, '.', '-' and"
            " '_', not starting with '.'"
        )
    if name == PLAYWRIGHT_REPORT:
        raise ValueError(f"{owner}: {name} is the task page's, not an artifact")


def _earlier_task(
    task: Callable[[], None], earlier: set[tuple[str, str]]
) -> tuple[str, str] | None:
    """The stage and name of `task`, if it is a task of one of the `earlier` stages."""
    # A task of the same stage, named bare in its class body, is still a staticmethod.
    fn = getattr(task, "__func__", task)
    stage, _, name = _qualname(fn).rpartition(".")
    if not hasattr(fn, "bettertest_task") or (stage, name) not in earlier:
        return None
    return stage, name


def _qualname(task: Any) -> str:
    """`task` as Python names it, like Build.backend."""
    return getattr(getattr(task, "__func__", task), "__qualname__", repr(task))


def _sandbox() -> dict:
    if _target is None:
        raise RuntimeError(
            "this task has no sandbox: give it (or its stage) an image or a vm"
        )
    return _target


def _call(argv: list[str | Path]) -> None:
    code = subprocess.call(argv)
    if code != 0:
        raise SystemExit(code)


def run(command: str) -> str:
    """Run a shell command inside this task's container or vm. Returns what it printed on stdout,
    which goes to the task's log as well. A non-zero exit fails the task."""
    sandbox = _sandbox()
    print(f"$ {command}", flush=True)
    # Its process group is killed if its stdin ends first: only this task holds that (ssh, or the
    # `alive` fifo), and a hung command would outlive it. A background list's stdin is /dev/null,
    # hence fd 3.
    watch = "exec 3<&0; { read -r _ <&3; kill -KILL 0; } &"
    if _secrets_file is not None:
        command = f"export BETTERTEST_SECRETS={_secrets_file}\n{command}"
    command = f"{watch} ({command}\n) </dev/null 3<&-; c=$?; kill $!; exit $c"
    if sandbox["kind"] == "container":
        code, output = _in_container(sandbox["commands"], command)
    else:
        ssh = [sandbox["ssh"], *sandbox["options"].split(), "bt@127.0.0.1", command]
        pipe = subprocess.PIPE
        with subprocess.Popen(ssh, stdin=pipe, stdout=pipe, stderr=pipe) as process:
            assert process.stdout and process.stderr
            output = _relay(process.stdout.fileno(), process.stderr.fileno())
            code = process.wait()
    if code != 0:
        raise SystemExit(code)
    return output.decode(errors="replace")


def _in_container(commands: str, command: str) -> tuple[int, bytes]:
    """Runs `command` in the container with the shell it idles in (see worker.rs), which is much
    quicker than a docker exec: names a directory beside `commands` holding the command and fifos
    for its stdout, stderr and exit code. Returns the exit code and what it printed on stdout."""
    name = os.urandom(8).hex()
    here = f"{os.path.dirname(commands)}/{name}"
    os.mkdir(here)
    try:
        # Whoever runs the next worker clears out what a killed task left here.
        os.chmod(here, 0o777)
        with open(f"{here}/command", "w") as f:
            f.write(command)
        # The container's user is likely another one, and umask would lock it out.
        for fifo in ("out", "err", "exit", "alive"):
            os.mkfifo(f"{here}/{fifo}")
            os.chmod(f"{here}/{fifo}", 0o666)
        # Opened before the shell opens it to write, which would wait for it otherwise.
        said = os.open(f"{here}/exit", os.O_RDONLY | os.O_NONBLOCK)
        fifo = _serving(commands)
        os.write(fifo, f"{name}\n".encode())
        os.close(fifo)
        # Held open while the command runs: if this task dies, so does the command (see run()).
        alive = os.open(f"{here}/alive", os.O_WRONLY)
        # In the order the shell opens them, or both sides wait forever.
        out = os.open(f"{here}/out", os.O_RDONLY)
        err = os.open(f"{here}/err", os.O_RDONLY)
        output = _relay(out, err)
        os.close(out)
        os.close(err)
        # The shell has it open by now (it opens `alive` after it), so this ends with the shell,
        # whatever ends that: empty when it was killed, by the command or with its container.
        os.set_blocking(said, True)
        code = os.read(said, 64)
        os.close(said)
        if not code:
            raise RuntimeError(
                "the shell running the command was killed before it said how the command"
                " ended: by the command, or with the container"
            )
        os.close(alive)
        return int(code), output
    finally:
        shutil.rmtree(here)


def _serving(commands: str) -> int:
    """`commands`, open to write, while the container's shell serves it."""
    try:
        # Without O_NONBLOCK, opening it waits forever for a container that is gone.
        return os.open(commands, os.O_WRONLY | os.O_NONBLOCK)
    except OSError as e:
        raise RuntimeError(f"the container is not running: {e}") from e


def _relay(out: int, err: int) -> bytes:
    """Copies `out` to stdout and `err` to stderr until both end. Returns what came from `out`."""
    sinks = {out: 1, err: 2}
    poll = select.poll()
    for source in sinks:
        poll.register(source, select.POLLIN)
    copied = bytearray()
    while sinks:
        ready = [source for source, _ in poll.poll()]
        flowing = False
        for source in ready:
            chunk = os.read(source, 65536)
            if not chunk:
                poll.unregister(source)
                del sinks[source]
                continue
            flowing |= len(chunk) == 65536
            if source == out:
                copied += chunk
            view = memoryview(chunk)
            while view:
                view = view[os.write(sinks[source], view) :]
        # A command that flushes every line (SQLite's tester) cost this process and the worker a
        # wakeup a line. So what follows is left to gather for a moment, unless the other stream
        # speaks, whose lines go in their place, or the command ends. Not when both spoke at once:
        # which came first is lost already. Nor while it pours out, which gathering would hold up.
        if len(ready) == 1 and ready[0] in sinks and not flowing:
            poll.modify(ready[0], 0)  # Wakes only when it ends.
            poll.poll(GATHER * 1000)
            poll.modify(ready[0], select.POLLIN)
    return bytes(copied)


# Seconds what follows a line of a command waits, at most, to go on with it: as long as the worker
# gathers a task's lines into one event (LINES_WAIT).
GATHER = 0.02


def tests(*, total: int, failed: int, failures: Sequence[str] = ()) -> None:
    """Say how many tests this task ran, and how many of them failed. The run's page adds them up
    over every task. `failures` names the tests that failed, as the log does: the task's page opens
    its log at the first line naming one, and marks the first line naming each of the first ten."""
    files = _inside("tests()")
    # The boss takes whole numbers from 0, and a task that passed would fail at its end for
    # anything else (a float of a test runner's summary, say), so refuse it here, where it is.
    for count in (total, failed):
        if isinstance(count, bool) or not isinstance(count, int) or count < 0:
            raise ValueError(
                f"tests(): total and failed are whole numbers from 0, not {count!r}"
            )
    failures = _listed("tests(): failures", failures)
    for failure in failures:
        if not isinstance(failure, str):
            raise TypeError(f"tests(): failures are test names, not {failure!r}")
    said = {"total": total, "failed": failed, "failures": list(failures[:10])}
    Path(files["dir"], "tests").write_text(json.dumps(said))


def _inside(what: str) -> dict:
    """This task's files (see _files), which `what` needs."""
    if _files is None:
        raise RuntimeError(f"only a task can call {what}")
    return _files


def copy(local: str | Path, remote: str) -> None:
    """Copy a file from the worker into this task's container or vm."""
    sandbox = _sandbox()
    print(f"$ copy {local} {remote}", flush=True)
    # docker cp and scp take a path with a colon in it for a container's or a host's, unless it
    # starts with a directory.
    local = os.path.abspath(local)
    if sandbox["kind"] == "container":
        _call(["docker", "cp", local, f"{sandbox['id']}:{remote}"])
    else:
        _scp(sandbox, local, f"bt@127.0.0.1:{remote}")


def cache(name: str, *, key_files: Sequence[str], path: str) -> None:
    """Keep directory `path` of this task's container on the worker, for later tasks and runs
    there: a cache, like cargo's registry. It is keyed by `name` and the contents of `key_files`
    (paths in the checkout, like "Cargo.lock"), so a changed lock file starts an empty one. Call
    it before anything writes to `path`, which must not exist in the image or be empty.

    Tasks that run at the same time with the same key share the one directory, read and write:
    use it for tools that lock their own cache (cargo, npm, pip). A worker's sweep removes keys
    no task has used for two weeks, and the least recently used ones while its disk stays low.
    """
    sandbox = _sandbox()
    if sandbox["kind"] != "container":
        raise RuntimeError("cache() needs the task to run in a container")
    if not _ARTIFACT_NAME.fullmatch(name):
        raise ValueError(f"cache {name!r}: names are letters, digits, '.', '-' and '_'")
    assert _files is not None  # set with _target
    import hashlib  # here, not at the top: most tasks never get here
    import shlex

    digest = hashlib.sha256()
    for key_file in _listed("cache(): key_files", key_files):
        contents = Path(_files["dir"], "src", key_file).read_bytes()
        digest.update(f"{key_file}\0{len(contents)}\0".encode())
        digest.update(contents)
    kept = f"{name}-{digest.hexdigest()[:16]}"
    host = os.path.join(sandbox["caches"], kept)
    try:
        os.mkdir(host)
        # The container's user is likely another one, and umask would lock it out.
        os.chmod(host, 0o777)
    except FileExistsError:
        pass  # Made by an earlier task, which opened it to everyone then.
    # Its modification time is when a task last used it, which a sweep goes by.
    try:
        os.utime(host)
    except PermissionError:
        pass  # Another user's, not opened to everyone: it only goes sooner.
    # The worker mounts its caches there in every container (see worker.rs). A link is there
    # already where a task before this one in the same container called cache() for `path`.
    linked = shlex.quote(path)
    run(
        f'mkdir -p "$(dirname {linked})"'
        f" && {{ [ -L {linked} ] || [ ! -e {linked} ] || rmdir {linked}; }}"
        f" && ln -sfn /.bettertest-caches/{kept} {linked}"
    )


def _scp(sandbox: dict, source: str | Path, destination: str | Path) -> None:
    options = sandbox["options"].split()
    # -r: an artifact may be a directory.
    _call([sandbox["scp"], "-r", "-S", sandbox["ssh"], *options, source, destination])


def reboot() -> None:
    """Reboot this task's vm. Returns once it is back up and ssh works again."""
    sandbox = _sandbox()
    if sandbox["kind"] != "vm":
        raise RuntimeError("reboot() needs the task to run in a vm")
    print("$ reboot", flush=True)
    import http.client  # see _fetch

    url = urllib.parse.urlsplit(sandbox["reboot"])
    connection = http.client.HTTPConnection(url.netloc)
    connection.request("POST", url.path)
    response = connection.getresponse()
    if response.status != 200:
        # The worker's reason, including the console tail, is the body.
        body = response.read().decode(errors="replace").strip()
        raise RuntimeError(f"{sandbox['reboot']} said {response.status}: {body}")


def artifact(path: str | Path, *, name: str) -> None:
    """Publish a file or a directory this task made, like a build output, a screenshot or a test
    report, as `name`. Like run(), `path` is inside this task's container or vm, or on the worker
    when the task has neither. Once the task ends the boss keeps it, shows it on the task page,
    and gives a file to later tasks that ask for it with get_artifact(). A directory is served as
    it is, each file at its path in it. Names are unique within a task.
    """
    _artifact_name("artifact()", name)
    print(f"$ artifact {path}", flush=True)
    _publish(path, name)


def _publish(path: str | Path, name: str) -> str:
    """Copies `path` into this task's outputs as `name`. Returns where it put it."""
    files = _inside("artifact() or playwright()")
    published = os.path.join(files["dir"], "outputs", name)
    if os.path.exists(published):
        raise ValueError(f"this task already published an artifact named {name}")
    # Into a hidden directory the worker never publishes first: a copy cut short is no artifact.
    partial = os.path.join(
        tempfile.mkdtemp(prefix=".", dir=os.path.dirname(published)), name
    )
    if _target is None:
        if os.path.isdir(path):
            shutil.copytree(path, partial, symlinks=True)
        else:
            shutil.copyfile(path, partial)
    elif _target["kind"] == "container":
        _call(["docker", "cp", f"{_target['id']}:{path}", partial])
    else:
        _scp(_target, f"bt@127.0.0.1:{path}", partial)
    os.rename(partial, published)
    return published


def playwright(report: str | Path) -> None:
    """Show Playwright's HTML report, the directory its html reporter wrote (playwright-report
    unless the config names another), on this task's page: the trace of its first failed test (or
    of its first test, when none failed) in Playwright's trace viewer, when the config says
    trace: "on" (or "retain-on-failure"), and the report itself otherwise. The report is no
    artifact. Like run(), `report` is inside this task's container or vm, or on the worker when
    the task has neither.
    """
    import base64  # here, not at the top: other tasks never need them
    import io
    import zipfile

    print(f"$ playwright {report}", flush=True)
    index = Path(_publish(report, PLAYWRIGHT_REPORT), "index.html").read_text()
    # The report's data is a zip in the page, as a data url.
    data = re.search(r"data:application/zip;base64,([A-Za-z0-9+/=]+)", index)
    if data is None:
        raise ValueError(
            f"{report} is not a Playwright HTML report: its index.html has no data"
        )
    with zipfile.ZipFile(io.BytesIO(base64.b64decode(data[1]))) as zipped:
        files = json.loads(zipped.read("report.json"))["files"]
    tests = [test for file in files for test in file["tests"]]
    failed = [test for test in tests if test["outcome"] == "unexpected"]
    # The trace of its last try, by its path in the report; '' shows the report.
    traces = [
        attachment["path"]
        for test in (failed or tests)[:1]
        for result in test["results"]
        for attachment in result.get("attachments", [])
        if attachment["name"] == "trace"
    ]
    trace = traces[-1] if traces else ""
    Path(_inside("playwright()")["dir"], "playwright").write_text(trace)


def get_artifact_this_run(task: Callable[[], None], *, name: str) -> Path:
    """Where artifact `name`, which `task` published earlier in this run, is on this worker. A path
    to the file, not its contents: open it, or copy() it into the sandbox. `task` is a task of
    this pipedef, like Build.packages, so the IDE checks it.
    """
    # "Render.frame" for a task defined in class Render.
    qualname = _qualname(task)
    stage, _, task_name = qualname.rpartition(".")
    files = _task_files(f"Can't get artifact {name} of {qualname}")
    url = f"{files['boss']}/api/run/{files['run']}/artifact"
    return _fetch(files, url, ["this-run", stage, task_name, name], None)


def get_artifact(*, pipeline: str, stage: str, task: str, name: str, run: str) -> Path:
    """Where artifact `name` of task `stage.task` in a run of `pipeline` is on this worker: the
    newest run in which the task passed and published it (run=LATEST), or a run picked by its
    id, like "6dfde7". Any pipeline, this one included. Earlier runs may have had other tasks, so
    everything is named by strings; for this run, get_artifact_this_run() can check the task.
    """
    what = f"{name} of {pipeline} {stage}.{task}"
    files = _task_files(f"Can't get artifact {what}")
    url = f"{files['boss']}/api/pipeline/{pipeline}/run/{run}/artifact"
    return _fetch(files, url, [pipeline, run, stage, task, name], what)


def _task_files(cant: str) -> dict:
    files = _inside("get_artifact() or get_artifact_this_run()")
    if files["boss"] is None:
        raise LookupError(
            f"{cant}: this task runs alone, outside any run (dispatch), so there is no boss to"
            " ask."
        )
    return files


def _fetch(files: dict, url: str, parts: list[str], announce: str | None) -> Path:
    """Downloads `url` + /stage/task/name from the boss (`files` says where it is) into this task's
    inputs, once. `parts` name the copy; `announce` says what it is, to log which run it came from.
    """
    for part in parts:
        if not _ARTIFACT_NAME.fullmatch(part):
            raise ValueError(
                f"{part!r} is not a pipeline, run, stage, task or artifact name"
            )
    path = Path(files["dir"], "inputs", ".".join(parts))
    if path.is_file():
        return path
    # Here, not at the top: most tasks never get here, and importing these takes 25 ms.
    import http.client
    import socket
    import ssl

    parsed = urllib.parse.urlsplit("/".join([url, *parts[-3:]]))
    # Over HTTPS the boss's certificate is for a name DNS may not know, so this connects to the
    # address the boss called the worker from and checks the certificate against the name in the
    # url, with the machine's trust store.
    address = files.get("boss_address")
    if address:
        host, _, port = address.rpartition(":")
        context = ssl.create_default_context()
        connection = http.client.HTTPSConnection(parsed.netloc, context=context)
        # A connection that has its socket already does not open one to the name.
        connection.sock = context.wrap_socket(
            socket.create_connection((host.strip("[]"), int(port))),
            server_hostname=parsed.hostname,
        )
    else:
        connection = http.client.HTTPConnection(parsed.netloc)
    # A locked-down boss lets a running task read what its run needs, by this token.
    token = files.get("boss_token")
    headers = {"Authorization": f"Bearer {token}"} if token else {}
    connection.request("GET", parsed.path, headers=headers)
    response = connection.getresponse()
    if response.status != 200:
        # The boss says why it has no such file. Its message is the whole story.
        raise LookupError(response.read().decode())
    # The file appears under its name only once complete, so a half download is never used.
    partial = path.with_name(f".{path.name}.partial")
    with response, open(partial, "wb") as f:
        shutil.copyfileobj(response, f)
    partial.rename(path)
    if announce:
        run = response.headers.get("bettertest-run", "").replace("-", "")[:6]
        print(f"got {announce} from run {run}", flush=True)
    return path


# The run views are drawn for. Set by the glue script; None outside views.
_run: dict | None = None

# Where views ask the boss for logs, and glue answers. Set by the glue script: stdout is stderr.
_answers = sys.__stdout__


def view(wide: bool = False):
    """Mark a function of the pipedef as a view of its runs, shown on a run's results page.

    It is called with the run, a dict as GET /api/run/<id> gives it (its state, its stages, their
    tasks with each one's state, started, ended and tests), and returns a Plotly figure: a dict
    of `data` and `layout`, which needs nothing installed, or a plotly.graph_objects.Figure where
    plotly is. Or it returns embed(...), to show an HTML artifact, or None, to show nothing.
    log() reads a task's log. `wide` gives the view the page's whole width rather than a column
    of it.
    """

    def decorator(fn: Callable[[dict], Any]):
        fn.bettertest_view = wide  # ty: ignore[missing-attribute]
        return fn

    return decorator


def _run_task(task: Callable[[], None]) -> tuple[str, str, dict]:
    """The stage and name of `task`, a task of this pipedef like Check.version, and the run's
    record of it."""
    if _run is None:
        raise RuntimeError("only a view can read the run it is drawn for")
    qualname = _qualname(task)
    stage, _, name = qualname.rpartition(".")
    for stage_run in _run["stages"]:
        for task_run in stage_run["tasks"]:
            if (stage_run["name"], task_run["name"]) == (stage, name):
                return stage, name, task_run
    raise LookupError(f"run {_run['id']} has no task {qualname}")


def log(task: Callable[[], None]) -> str:
    """The log of `task`, like Check.version, in the run the view is drawn for."""
    _, _, task_run = _run_task(task)
    # To the boss, which answers on stdin: see glue.py.
    print(
        json.dumps({"log": task_run["id"]}),
        file=_answers,
        flush=True,
    )
    return json.loads(sys.stdin.readline())


def embed(task: Callable[[], None], *, name: str) -> dict:
    """What a view returns to show HTML artifact `name` of `task`, like a test report, on the
    results page, in a frame of its own."""
    stage, task_name, _ = _run_task(task)
    _artifact_name("embed()", name)
    return {
        "page": f"/api/run/{_run['id'] if _run else ''}/artifact/{stage}/{task_name}/{name}"
    }


def views_json(pipedef: dict[str, Any]) -> str:
    """What every view of the pipedef shows of the run, as JSON for the results page. A view that
    fails shows why instead, and the others still show."""
    import traceback  # here, not at the top: tasks never need it

    views = []
    for name, fn in pipedef.items():
        if not callable(fn) or not hasattr(fn, "bettertest_view"):
            continue
        shown = {"name": name, "wide": fn.bettertest_view}
        try:
            figure = fn(_run)
            if figure is None:
                continue
            if hasattr(figure, "to_json"):
                figure = json.loads(figure.to_json())
            if not isinstance(figure, dict) or not {"data", "page"} & figure.keys():
                raise TypeError(
                    f"view {name} returns a Plotly figure or embed(...), not {figure!r}"
                )
            # A chart with no points would show empty axes: nothing to show.
            traces = figure.get("data", [{}])
            if not any(t.get("x", t.get("y", t.get("values", 1))) for t in traces):
                continue
            drawn = figure if "page" in figure else {"figure": figure}
            # Each view's JSON is its own, so one that json cannot write (a datetime in its
            # figure, say) shows why in its place, rather than leaving every view of the run blank.
            views.append(json.dumps({**shown, **drawn}))
        except Exception:  # noqa: BLE001 (a broken view shows why in its place)
            views.append(json.dumps({**shown, "error": traceback.format_exc()}))
    return f"[{', '.join(views)}]"
