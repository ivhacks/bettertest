import enum
import inspect
import json
import math
import os
import re
import select
import shutil
import subprocess
import sys
import tempfile
import types
import urllib.parse
from collections.abc import Callable, Iterable, Sequence
from pathlib import Path
from typing import Any, Literal, TypeVar, overload

Arch = Literal["x86_64", "aarch64"]
_Task = TypeVar("_Task", bound=Callable[..., None])


class Labels(enum.Enum):
    """The worker labels a pipeline picks its workers by. Declare them once per pipedef, as a
    subclass with one member per label:

        class Label(Labels):
            x86 = "x86"
            arm = "arm"

    Then `@task(labels=[Label.arm])` runs the task on whichever connected worker has every label
    it lists (the boss picks one at random), and the IDE flags a label the pipedef did not declare
    (`Label.amr`). Each worker has the label of its architecture: x86 or arm.
    """


class Artifact:
    """A `docker save` tarball that another task published with artifact(), as the image of a task
    or a Sandbox, which then depends on that task:

        @task(image=Artifact(build_image, "app.tar"))

    The worker fetches it from the boss and loads it, once for each content: a tarball rebuilt with
    other contents is loaded anew.
    """

    def __init__(self, task: Callable[..., None], name: str):
        self.task = task
        self.name = name


class _Dependency:
    """What depends() leaves as a parameter's default, until the task runs."""

    def __init__(self, task: Callable[..., None], name: str | None):
        self.task = task
        self.name = name


class _Either:
    """What either() leaves as a parameter's default, until the task runs."""

    def __init__(self, choices: tuple[_Dependency, ...]):
        self.choices = choices


def depends(task: Callable[..., None], name: str | None = None) -> Any:
    """The default of a task's parameter: a file that `task` publishes with artifact(). The task starts once `task` has passed, and gets the file's path on the worker:

        @task(image="alpine", labels=[Label.x86])
        def test_app(app: Path = depends(build_app)):
            copy(app, "/usr/local/bin/app")

    `name` says which artifact, for a `task` that publishes several.
    """
    return _Dependency(task, name)


def either(*choices: _Dependency) -> Any:
    """The default of a task's parameter: a file of any one of these tasks, each written with
    depends(). For the same binary built once per architecture:

        @task(image="alpine")
        def test_app(app: Path = either(depends(build_arm), depends(build_x86))):
            copy(app, "/usr/local/bin/app")

    The task starts as soon as one of them has passed, and gets only the file of the one chosen.
    It runs on a worker that has the labels of that one too, so a task that takes build_arm's
    binary runs on an arm worker. Tasks after that also run on x86 workers, once build_x86 has
    passed. One of them failing fails the run but stops none of these tasks: they are skipped
    only when none of them passed.
    """
    if len(choices) < 2 or not all(isinstance(c, _Dependency) for c in choices):
        raise TypeError(
            "either() takes two or more depends(...), like either(depends(a), depends(b))"
        )
    return _Either(choices)


class Sandbox:
    """A container or VM that several tasks share, declared once at the top of the pipedef:

        DEBIAN = Sandbox(
            labels=[Label.x86],
            vm="https://cloud.debian.org/images/cloud/trixie/latest/debian-13-genericcloud-amd64.qcow2",
        )

    Then `@task(sandbox=DEBIAN)` runs a task in it. The boss starts it for the first task that uses
    it, and stops it after the last, so what one task does to it, the next one finds: install a
    package in one, reboot in the next, check it in a third. Its tasks take turns; different
    sandboxes run at the same time. It takes `labels`, and an `image` or a `vm` (with `arch`, as
    in task()). The vm url is the image's own, not the boss.

    A Sandbox only says where its tasks run. Their order comes from what they depend on, so each
    has to depend on the one before it, or the pipedef does not parse. `independent=True` says that
    tasks which do not depend on each other do not mind which goes first. `parallel=True` says they
    do not mind running at the same time either: for small tasks, where starting a sandbox each
    would take longer than the tasks.
    """

    def __init__(
        self,
        *,
        image: str | Artifact | None = None,
        vm: str | None = None,
        arch: Arch | None = None,
        labels: Sequence[Labels] = (),
        independent: bool = False,
        parallel: bool = False,
    ):
        _one_place("a Sandbox", image, vm, arch)
        if image is None and vm is None:
            raise ValueError("a Sandbox is an image or a vm: give it one of them")
        self.image = image
        self.vm = vm
        self.arch = arch
        self.labels = labels
        self.independent = independent or parallel
        self.parallel = parallel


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
#   (where depends() and get_artifact() save what they fetch).
#   boss, run: whose artifacts to fetch from where. None outside any run (dispatch).
#   commit, repo: the commit the run tests, and the url of the repo it is in (credentials
#   included), for a task that clones it. None for a run of a pipeline that is a file.
_files: dict | None = None


def commit() -> str | None:
    """The commit this task's run tests, as a run of a pipeline in a git repo does. None for a run
    of a pipeline that is a file, and outside any run (dispatch)."""
    return _files.get("commit") if _files is not None else None


def repo() -> str | None:
    """The url of the git repo this task's pipeline is in, credentials included, as the boss was
    given it: what a task that clones the repo clones from. None for a pipeline that is a file."""
    return _files.get("repo") if _files is not None else None


# Constants: the pipedef's settings for the boss, a finite list, each with its default and type.
# A pipedef sets one as an attribute of the library, `bettertest.AUTO_REBASE = True`, or by
# assigning the name at its top level, `AUTO_REBASE = True`.
_CONSTANTS: dict[str, bool] = {
    # Rebase the run's commit onto the repo's default branch before any task runs, and run every
    # task on the rebased source. A rebase that conflicts fails the run, and no task runs.
    "AUTO_REBASE": False,
}


def _unknown_constant(name: str) -> str:
    import difflib  # here, not at the top: only a mistake needs it

    known = ", ".join(_CONSTANTS)
    close = difflib.get_close_matches(name, _CONSTANTS, n=1)
    meant = f"; did you mean {close[0]}?" if close else ""
    return f"{name} is not a bettertest constant{meant} The constants are: {known}"


def _constant(name: str, value: object) -> None:
    default = _CONSTANTS[name]
    if type(value) is not type(default):
        raise TypeError(
            f"{name} is {type(default).__name__}, not {value!r}"
        )


class _Constants(types.ModuleType):
    """The library as a pipedef sees it: setting an attribute that is not a constant fails, and so
    does reading one that is neither the library's nor a constant."""

    def __setattr__(self, name: str, value: object) -> None:
        if name in _CONSTANTS:
            _constant(name, value)
        elif not hasattr(self, name):
            raise AttributeError(_unknown_constant(name))
        super().__setattr__(name, value)

    def __getattr__(self, name: str) -> Any:
        if name.startswith("__"):
            raise AttributeError(name)
        raise AttributeError(_unknown_constant(name))


# The pipedef's namespace, set by the glue script. A task is called what the pipedef calls it there.
_pipedef: dict[str, Any] = {}

# Every function @task marked, in the order the pipedef defines them.
_declared: list[Callable[..., None]] = []

# What the pipedef calls each of them, by id. See _name().
_names: dict[int, list[str]] = {}

# Groups declared with `with group(name, color):`, by name: their hex color.
_groups: dict[str, str] = {}

# The group a @task is in right now (set by the group context manager, None outside one).
_current_group: str | None = None

# Which group each declared task belongs to, by id(fn).
_task_groups: dict[int, str] = {}

_HEX_COLOR = re.compile(r"#(?:[0-9a-fA-F]{3}){1,2}")


def _normalize_hex(color: str) -> str:
    """Normalizes #RGB to #RRGGBB, lowercase."""
    color = color.lower()
    if len(color) == 4:
        return "#" + color[1] * 2 + color[2] * 2 + color[3] * 2
    return color


class group:
    """Group tasks together in the run page's graph view. Used as a context manager:

        with group("unit", "#3b82f6"):
            @task(image="python:3.13", labels=[Label.x86])
            def test_a():
                run("pytest tests/a")

            @task(image="python:3.13", labels=[Label.x86])
            def test_b():
                run("pytest tests/b")

    Every @task inside the `with` block belongs to the group. The color is #RGB or #RRGGBB.
    Groups cannot be nested, and each name may only be used once per pipedef.
    """

    def __init__(self, name: str, color: str):
        if not isinstance(name, str) or not name:
            raise ValueError("group name must be a non-empty string")
        if not isinstance(color, str) or not _HEX_COLOR.fullmatch(color):
            raise ValueError(
                f"group {name!r}: color must be #RGB or #RRGGBB, not {color!r}"
            )
        self._name = name
        self._color = _normalize_hex(color)

    def __enter__(self):
        global _current_group
        if _current_group is not None:
            raise ValueError(
                f"cannot nest group {self._name!r} inside group {_current_group!r}"
            )
        if self._name in _groups:
            raise ValueError(
                f"group {self._name!r} was already used earlier in this pipedef"
            )
        _groups[self._name] = self._color
        _current_group = self._name
        return self

    def __exit__(self, *exc):
        global _current_group
        _current_group = None
        return False


LATEST = "latest"
"""get_artifact(run=LATEST): the newest run in which the task passed and published the artifact."""

# Where playwright() keeps the report among the task's files: the task's page's, not an artifact.
PLAYWRIGHT_REPORT = "playwright-report"

# Artifact names end up in file paths and URLs. The boss checks the same rule.
_ARTIFACT_NAME = re.compile(r"[A-Za-z0-9_\-][A-Za-z0-9_.\-]*")
# A run id, whole, as the boss writes it.
_RUN_ID = re.compile(r"[0-9a-fA-F-]{32,36}")


def _one_place(
    who: str,
    image: str | Artifact | None,
    vm: str | None,
    arch: Arch | None,
) -> None:
    """Refuses a task or a Sandbox that says two things about where it runs, or an arch
    without a vm."""
    if image is not None and vm is not None:
        raise ValueError(f"{who} gets an image or a vm, not both")
    if arch is not None and vm is None:
        raise ValueError(f"{who}: arch is the architecture of a vm: give it a vm too")


def task(
    *,
    image: str | Artifact | None = None,
    vm: str | None = None,
    arch: Arch | None = None,
    timeout: float | None = None,
    labels: Sequence[Labels] = (),
    sandbox: Sandbox | None = None,
    depends: Sequence[Callable[..., None]] = (),
    secrets: Sequence[str] = (),
    disabled: bool = False,
):
    """Mark a function at the pipedef's top level as a task.

    A task starts as soon as every task it depends on has passed: at once, when it depends on none.
    If one of them fails, it is skipped. Nothing else orders tasks, where they are in the file least
    of all. It depends on the tasks whose files its parameters ask for (see depends()), and on those
    `depends` lists, whose files it does not need: the one that installed what it tests, say, in
    the Sandbox they share.

    The task runs on whichever connected worker has every one of `labels` (see Labels). The boss
    picks one of those at random. `image` gives the task its own docker container (an image name,
    the URL of a `docker save` tarball, or an Artifact of another task), `vm` its own virtual
    machine (a URL to a qcow2 image, the image's own). run() executes commands inside it. With
    neither, the task body still runs on the worker, but run() is unavailable.

    `arch` is the vm's architecture: the worker's own when left out, which it runs at full speed
    (kvm), or another, which it emulates, slowly.

    `sandbox` runs it in a Sandbox that other tasks share too (see Sandbox), instead of labels,
    image, vm and arch.

    `timeout` is how many seconds the task body may take. Once they are up, the task is killed,
    along with everything it started, and fails. Starting its sandbox does not count.

    `secrets` names secrets the boss keeps (its Secrets page) that the task gets. Their values are
    in a read-only YAML file of the task's own, `NAME: "value"` a line, under /run/secrets in its container or vm, or on the worker for a task without a
    sandbox; BETTERTEST_SECRETS names it for the task body and run()'s commands. The boss masks the
    values in the task's log. A secret the boss does not have fails the task, naming it.

    `disabled` keeps the task out of a normal run: New Run, a webhook, a restart of the run. The
    boss skips it at once, without a worker, and the skip does not fail the run. Play on
    that task's page runs it, in its own run, with its secrets, artifacts and logs. Only disabled tasks may depend on it.
    """
    _one_place("a task", image, vm, arch)
    if sandbox is not None and (labels or (image, vm, arch) != (None,) * 3):
        raise ValueError(
            "a task in a Sandbox runs where the Sandbox is: leave out labels, image, vm and arch"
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
        raise TypeError(f"disabled is True or False, not {disabled!r}")

    def decorator(fn: _Task) -> _Task:
        _declared.append(fn)
        if _current_group is not None:
            _task_groups[id(fn)] = _current_group
        fn.bettertest_task = {  # ty: ignore[missing-attribute]
            "labels": labels,
            "image": image,
            "vm": vm,
            "arch": arch,
            "timeout": timeout,
            "sandbox": sandbox,
            "depends": depends,
            "secrets": secrets,
            "disabled": disabled,
        }
        return fn

    return decorator


def _sandbox_json(who: str, sandbox: Sandbox) -> dict:
    return {
        "labels": _label_values(who, sandbox.labels),
        "image": _image(who, sandbox.image),
        "vm": sandbox.vm,
        "arch": sandbox.arch,
        "parallel": sandbox.parallel,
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


def dump_json() -> str:
    """The pipeline the pipedef defines, as JSON for the boss."""
    # The name of each Sandbox the pipedef declares, by id: the name it is assigned to.
    sandbox_names: dict[int, str] = {}
    for name, value in _pipedef.items():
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
    tasks: dict[str, dict[str, Any]] = {}
    # By task, every task it depends on, directly or not.
    behind: dict[str, set[str]] = {}
    # The last task so far in each Sandbox whose tasks have to be in line.
    last_in: dict[str | None, str] = {}
    for fn in _declared:
        name = _name(fn)
        own = fn.bettertest_task  # ty: ignore[missing-attribute]
        sandbox = own["sandbox"]
        sandbox_name = sandbox_names.get(id(sandbox))
        if sandbox is not None:
            if sandbox_name is None:
                raise ValueError(
                    f"{name}: its Sandbox is not one the pipedef declares at its top level, like"
                    " DEBIAN = Sandbox(...)"
                )
            if sandbox_name not in used:
                used[sandbox_name] = _sandbox_json(f"Sandbox {sandbox_name}", sandbox)
        labels = _label_values(name, own["labels"])
        needs = _needs(name, fn)
        for needed in needs:
            if needed not in tasks:
                raise ValueError(
                    f"{name} depends on {needed}, which is defined after it: move it above"
                )
            if tasks[needed]["disabled"] and not own["disabled"]:
                raise ValueError(
                    f"{name} depends on {needed}, which is disabled: disable {name} too"
                )
        behind[name] = set(needs).union(*(behind[needed] for needed in needs))
        if sandbox is not None and not sandbox.independent:
            before = last_in.get(sandbox_name)
            if before is not None and before not in behind[name]:
                raise ValueError(
                    f"{name} and {before} share Sandbox {sandbox_name}, and neither depends on the"
                    f" other: add depends=[{before}] to {name}, or independent=True to"
                    f" {sandbox_name} if it does not matter which goes first"
                )
            last_in[sandbox_name] = name
        task_group = _task_groups.get(id(fn))
        task_dict: dict[str, Any] = {
            "name": name,
            "labels": labels,
            "image": _image(name, own["image"]),
            "vm": own["vm"],
            "arch": own["arch"],
            "timeout": own["timeout"],
            "sandbox": sandbox_name,
            "needs": needs,
            "secrets": list(dict.fromkeys(_secrets(name, own["secrets"]))),
            "disabled": own["disabled"],
        }
        if task_group is not None:
            task_dict["group"] = task_group
        if choices := _choices(name, fn):
            task_dict["either"] = [_name(c.task) for c in choices]
        if kept := getattr(fn, "bettertest_cache", None):
            kept.check(name, fn)
            task_dict["cached"] = True
        tasks[name] = task_dict
    unused = sorted(set(sandbox_names.values()) - set(used))
    if unused:
        raise ValueError(f"no task runs in Sandbox {', '.join(unused)}")
    result: dict[str, Any] = {
        "tasks": list(tasks.values()),
        "sandboxes": used,
    }
    if _groups:
        result["groups"] = _groups
    constants = dict(_CONSTANTS)
    library = sys.modules["bettertest"].__dict__
    for name in _CONSTANTS:
        if name in library:
            constants[name] = library[name]
        # Assigned at the top level, AUTO_REBASE = True, it wins over the library's attribute.
        if name in _pipedef:
            _constant(name, _pipedef[name])
            constants[name] = _pipedef[name]
    result["constants"] = constants
    return json.dumps(result)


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


def _name(task: Any) -> str:
    """What the pipedef calls `task`. The boss and the worker know a task by that name, so it has
    to be one, and the task's alone."""
    # Once for the whole pipedef: SQLite's has 1,520 tasks.
    if not _names:
        _names.update((id(declared), []) for declared in _declared)
        for name, value in _pipedef.items():
            if id(value) in _names:
                _names[id(value)].append(name)
    names = _names.get(id(task))
    if names is None:
        raise ValueError(f"{task!r} is not a task: mark it with @task(...)")
    if len(names) == 1:
        return names[0]
    called = getattr(task, "__name__", repr(task))
    if names:
        raise ValueError(f"task {names[0]} is also called {names[1]}: give it one name")
    raise ValueError(
        f"task {called} is not at the pipedef's top level, or something defined after it has its"
        " name: give each task a name of its own"
    )


def _dependencies(
    owner: str, fn: Callable[..., None]
) -> dict[str, _Dependency | _Either]:
    """The files task `fn`, called `owner`, asks for, by parameter."""
    asked = {}
    for name, parameter in inspect.signature(fn).parameters.items():
        if parameter.kind is parameter.POSITIONAL_ONLY:
            raise ValueError(
                f"{owner}: its parameter {name} is positional-only, and tasks get theirs by name:"
                " leave out the /"
            )
        if isinstance(parameter.default, _Dependency | _Either):
            asked[name] = parameter.default
        elif parameter.default is parameter.empty and parameter.kind not in (
            parameter.VAR_POSITIONAL,
            parameter.VAR_KEYWORD,
        ):
            raise ValueError(
                f"{owner}: nothing says what its parameter {name} is: give it a default, like"
                f" {name}: Path = depends(build)"
            )
    return asked


def _needs(owner: str, fn: Callable[..., None]) -> list[str]:
    """The tasks that task `fn`, called `owner`, depends on, each once: those it lists, those whose
    files it asks for, and the one that publishes its image, or its Sandbox's."""
    own = fn.bettertest_task  # ty: ignore[missing-attribute]
    needs = list(_listed(f"{owner}: depends", own["depends"]))
    choices = _choices(owner, fn)
    asked = [d for d in _dependencies(owner, fn).values() if isinstance(d, _Dependency)]
    for dependency in [*asked, *choices]:
        if dependency.name is not None:
            _artifact_name(owner, dependency.name)
        needs.append(dependency.task)
    images = [own["image"], own["sandbox"] and own["sandbox"].image]
    needs += [image.task for image in images if isinstance(image, Artifact)]
    names = [_name(needed) for needed in needs]
    for choice in (_name(c.task) for c in choices):
        if names.count(choice) > 1:
            raise ValueError(
                f"{owner} names {choice} in either() and depends on it otherwise too:"
                " name it once"
            )
    return list(dict.fromkeys(names))


def _choices(owner: str, fn: Callable[..., None]) -> list[_Dependency]:
    """The alternatives of `owner`'s either(), if it has one."""
    found = [
        d.choices for d in _dependencies(owner, fn).values() if isinstance(d, _Either)
    ]
    if not found:
        return []
    if len(found) > 1:
        raise ValueError(f"{owner}: a task has one either() at most")
    for task in [fn, *(c.task for c in found[0])]:
        if getattr(task, "bettertest_task", {}).get("sandbox") is not None:
            raise ValueError(
                f"{owner}: either() places a task by the labels of the one it chooses:"
                " neither it nor those may be in a Sandbox"
            )
    return list(found[0])


def _image(owner: str, image: str | Artifact | None) -> str | dict | None:
    """`owner`'s image as parse dumps it: a name or url as it is, an Artifact as the task that
    publishes it and its name."""
    if not isinstance(image, Artifact):
        return image
    _artifact_name(owner, image.name)
    return {"task": _name(image.task), "name": image.name}


def _artifact_name(owner: str, name: Any) -> None:
    """Refuses a `name` that no artifact could have."""
    if not isinstance(name, str) or not _ARTIFACT_NAME.fullmatch(name):
        raise ValueError(
            f"{owner}: {name!r} is not an artifact name, which is letters, digits, '.', '-' and"
            " '_', not starting with '.'"
        )
    if name == PLAYWRIGHT_REPORT:
        raise ValueError(f"{owner}: {name} is the task page's, not an artifact")


def _start(name: str) -> None:
    """Runs task `name`, with the files it depends on."""
    fn = _pipedef[name]
    asked = _dependencies(name, fn).items()
    given = {parameter: _depended_on(_chosen(needed)) for parameter, needed in asked}
    kept = getattr(fn, "bettertest_cache", None)
    if kept is None:
        fn(**given)
    else:
        source = given.get(kept.source)
        if source is None:
            source = inspect.signature(fn).parameters[kept.source].default
        kept.run(name, fn, source, given)


def _chosen(needed: _Dependency | _Either) -> _Dependency:
    """The one dependency `needed` comes to: of an either(), the one the boss chose."""
    if isinstance(needed, _Dependency):
        return needed
    files = _task_files("Can't get the artifact of an either()")
    for choice in needed.choices:
        if _name(choice.task) == files.get("chose"):
            return choice
    raise LookupError("the boss chose none of this task's either(): update the boss")


def _depended_on(needed: _Dependency) -> Path:
    """The file `needed` asks for, fetched from this run."""
    task, name = _name(needed.task), needed.name
    files = _task_files(
        f"Can't get {f'artifact {name}' if name else 'the artifact'} of {task}"
    )
    url = f"{files['boss']}/api/run/{files['run']}/artifact/{task}"
    return _fetch(files, url, ["this-run", task], name, None)


def _sandbox() -> dict:
    if _target is None:
        raise RuntimeError("this task has no sandbox: give it an image or a vm")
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


@overload
def cache(name: str, *, key_files: Sequence[str], path: str) -> None: ...
@overload
def cache(
    *, keep: Sequence[str], path: str = "/src", source: str = "source"
) -> Callable[[_Task], _Task]: ...
def cache(
    name: str | None = None,
    *,
    key_files: Sequence[str] = (),
    path: str | None = None,
    keep: Sequence[str] | None = None,
    source: str = "source",
) -> Callable[[_Task], _Task] | None:
    """Keep directory `path` of this task's container on the worker, for later tasks and runs
    there: a cache, like cargo's registry. It is keyed by `name` and the contents of `key_files`
    (paths where the task runs, like "Cargo.lock"), so a changed lock file starts an empty one. Call
    it before anything writes to `path`, which must not exist in the image or be empty.

    Tasks that run at the same time with the same key share the one directory, read and write:
    use it for tools that lock their own cache (cargo, npm, pip). A worker's sweep removes keys
    no task has used for two weeks, and the least recently used ones while its disk stays low.

    As a decorator, @cache reuses a build's work from run to run:

        @task(image="rust:alpine")
        @cache(keep=["target"])
        def build(source: Path = depends(clone)):
            run("cd /src && cargo build")
            artifact("/src/target/debug/app", name="app")

    Before the body runs, it unpacks the tarball `source` names into `path` in the container.
    Every file there is the tarball's, and what an earlier run left is gone, but for the
    directories `keep` lists (relative to `path`), which are as this task last left them on this
    worker (links to them; empty at first). `path` must not be in the image. Files whose contents did not change keep their old modification times, so cargo and
    make rebuild only what changed. The boss runs the task where it last passed, if that worker
    is free.

    Only one task at a time uses them; another running then on the same worker starts from
    nothing. So does the run after one that failed, or was cut short, and the first after the
    image or `keep` changed.
    """
    if keep is not None or name is None:
        if name is not None or key_files or keep is None:
            raise TypeError(
                'cache("name", key_files=[...], path=...) goes in a task body, and'
                " @cache(keep=[...]) on a task"
            )
        return _Kept(keep, "/src" if path is None else path, source).decorate
    if path is None:
        raise TypeError("cache() needs the path of the directory to keep")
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
    host = _kept_dir(sandbox, kept)
    # The worker mounts its caches there in every container (see worker.rs). A link is there
    # already where a task before this one in the same container called cache() for `path`.
    run(
        f"{_unlinkable(path)} ln -sfn /.bettertest-caches/{os.path.basename(host)} {shlex.quote(path)}"
    )


def _unlinkable(path: str) -> str:
    import shlex

    linked = shlex.quote(path)
    return (
        f'mkdir -p "$(dirname {linked})"'
        f" && {{ [ -L {linked} ] || [ ! -e {linked} ] || rmdir {linked}; }} &&"
    )


def _kept_dir(sandbox: dict, kept: str) -> str:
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
    return host


# What a path in @cache may be: it goes into shell commands as it is.
_PART = r"\.?[\w+\-][\w.+\-]*"
_KEPT_PATH = re.compile(rf"{_PART}(/{_PART})*", re.ASCII)


class _Kept:
    """A task's @cache."""

    def __init__(self, keep: Sequence[str], path: str, source: str):
        keep = _listed("@cache: keep", keep)
        if not keep:
            raise ValueError(
                "@cache: keep lists the directories to keep, like ['target']"
            )
        for kept in keep:
            if not isinstance(kept, str) or not _KEPT_PATH.fullmatch(kept):
                raise ValueError(
                    f"@cache: {kept!r} in keep is not a plain path inside the sources, like"
                    " 'build/target'"
                )
            if any(
                kept == o and keep.count(o) > 1 or kept.startswith(f"{o}/")
                for o in keep
            ):
                raise ValueError(f"@cache: {kept} is kept twice")
        if not (
            isinstance(path, str)
            and path.startswith("/")
            and _KEPT_PATH.fullmatch(path[1:])
        ):
            raise ValueError(
                f"@cache: path is a plain absolute path, like '/src', not {path!r}"
            )
        self.keep = sorted(keep)
        self.path = path
        self.source = source

    def decorate(self, fn: _Task) -> _Task:
        fn.bettertest_cache = self  # ty: ignore[missing-attribute]
        return fn

    def check(self, owner: str, fn: Callable[..., None]) -> None:
        own = fn.bettertest_task  # ty: ignore[missing-attribute]
        if own["sandbox"] is not None or own["image"] is None:
            raise ValueError(
                f"{owner}: @cache needs a container of the task's own (image=)"
            )
        # What a task with secrets writes to the directories kept would stay on the disk.
        if own["secrets"]:
            raise ValueError(
                f"{owner}: @cache is for builds, and a task with secrets has none"
            )
        if self.source not in inspect.signature(fn).parameters:
            raise ValueError(
                f"{owner}: @cache unpacks the tarball of parameter {self.source}, which it lacks:"
                f" give it {self.source}: Path = depends(clone), or name another with source="
            )

    def run(
        self, owner: str, fn: Callable[..., None], source: Any, given: dict
    ) -> None:
        import fcntl
        import hashlib
        import time

        sandbox = _sandbox()
        files = _inside("@cache")
        own = fn.bettertest_task  # ty: ignore[missing-attribute]
        # The path too: builds remember where they ran.
        key = json.dumps(
            [files.get("pipeline"), owner, own["image"], self.path, self.keep],
            default=str,
        )
        kept = f"{owner}-{hashlib.sha256(key.encode()).hexdigest()[:16]}"
        host = _kept_dir(sandbox, kept)
        lock = os.open(host, os.O_RDONLY)
        try:
            try:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                # Its own container holds it this once; waiting would hold up the run.
                base = f"/tmp/.bettertest-uncached-{os.urandom(8).hex()}"
                run(f"mkdir {base}")
                self.prepare(base, source, files, {})
                fn(**given)
                return
            marker = os.path.join(host, "kept.json")
            try:
                with open(marker) as f:
                    before = json.load(f)
                # Gone until this task passes, so a task killed midway leaves no cache.
                os.unlink(marker)
            except (OSError, ValueError):
                before = {}
            if not isinstance(before, dict):
                before = {}
            base = f"/.bettertest-caches/{kept}"
            now = self.prepare(base, source, files, before)
            fn(**given)
            # When it ended: the next run's changed files must be newer than what this one built.
            now["at"] = int(time.time())
            written = os.path.join(host, ".kept.json")
            with open(written, "w") as f:
                json.dump(now, f)
            try:
                os.chmod(written, 0o666)
            except PermissionError:
                pass
            os.replace(written, marker)
            try:
                os.utime(host)
            except PermissionError:
                pass
        finally:
            os.close(lock)

    def prepare(self, base: str, source: Any, files: dict, before: dict) -> dict:
        """Puts the sources in `path`, with links to what is kept in `base`/tree if `before` says
        the last task there passed."""
        import hashlib
        import posixpath
        import tarfile
        import time

        now = int(time.time())
        old = before.get("files") or {}
        # Times are whole seconds: what changes now must look newer than what was built before.
        if old and not (isinstance(before.get("at"), int) and before["at"] < now):
            old = {}
        members: dict[str, Any] = {}
        digests: dict[str, str] = {}
        with tarfile.open(source) as tar:
            for member in tar:
                name = posixpath.normpath(member.name)
                if name == ".":
                    continue
                if name.startswith(("/", "../")) or name == "..":
                    raise ValueError(f"@cache: {member.name} leads out of the sources")
                if any(name == k or name.startswith(k + "/") for k in self.keep):
                    raise ValueError(
                        f"@cache: the sources hold {name}, which keep would keep"
                    )
                above = posixpath.dirname(name)
                while above:
                    members.setdefault(above, None)
                    above = posixpath.dirname(above)
                if member.isdir():
                    members[name] = None
                    continue
                if member.isfile():
                    content = tar.extractfile(member)
                    assert content is not None
                    digest = hashlib.sha256(content.read()).hexdigest()
                elif member.issym():
                    digest = "link " + member.linkname
                else:
                    raise ValueError(
                        f"@cache: {member.name} is no file, directory or symlink"
                    )
                if any(k.startswith(name + "/") for k in self.keep):
                    raise ValueError(f"@cache: {name} in the sources is no directory")
                members[name] = member
                digests[name] = f"{member.mode & 0o777:o} {digest}"
            # A directory is as old as the newest change in it, so build scripts that watch one
            # see no change where there is none. Deepest first.
            inside: dict[str, Any] = {}
            for name in sorted(members, reverse=True):
                if name not in digests:
                    below = inside.get(name, hashlib.sha256()).hexdigest()
                    digests[name] = "dir " + below
                above = posixpath.dirname(name)
                into = inside.setdefault(above, hashlib.sha256())
                into.update(f"{name}\0{digests[name]}\n".encode())
            stamps: dict[str, tuple[str, int]] = {}
            for name, digest in digests.items():
                was = old.get(name)
                stamps[name] = (digest, was[1] if was and was[0] == digest else now)
            staged = os.path.join(files["dir"], "cached-source.tar")
            with tarfile.open(staged, "w", format=tarfile.GNU_FORMAT) as out:
                for name in sorted(members):
                    member = members[name]
                    entry = tarfile.TarInfo(name)
                    entry.mtime = stamps[name][1]
                    if member is None:
                        entry.type, entry.mode = tarfile.DIRTYPE, 0o755
                        out.addfile(entry)
                        continue
                    entry.mode = member.mode & 0o777
                    if member.issym():
                        entry.type, entry.linkname = tarfile.SYMTYPE, member.linkname
                        out.addfile(entry)
                    else:
                        entry.size = member.size
                        out.addfile(entry, tar.extractfile(member))
        tarball = f"/tmp/.bettertest-source-{os.urandom(8).hex()}.tar"
        copy(staged, tarball)
        os.unlink(staged)
        # path is a real directory, so that builds record it as where they ran. Only the
        # directories kept are links.
        steps = [f"mkdir {self.path}", f"cd {self.path}", f"tar -xf {tarball}"]
        if not old:
            steps.append(f"rm -rf {base}/tree")
        for k in self.keep:
            above = posixpath.dirname(k) or "."
            # Linking it in would make the directory above look changed.
            steps.append(
                f"mkdir -p {base}/tree/{k} {above} && touch -r {above} {tarball}"
                f" && ln -s {base}/tree/{k} {k} && touch -r {tarball} {above}"
            )
        steps.append(f"rm {tarball}")
        changed = sum(
            1
            for digest, at in stamps.values()
            if at == now and not digest.startswith("dir")
        )
        if old:
            print(
                f"@cache: reusing {', '.join(self.keep)}; files changed: {changed}",
                flush=True,
            )
        else:
            print("@cache: nothing kept from before, starting from scratch", flush=True)
        run(" && ".join(steps))
        return {"at": now, "files": stamps}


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
    and gives a file to tasks that ask for it with depends(). A directory is served as
    it is, each file at its path in it. Names are unique within a task.
    """
    _artifact_name("artifact()", name)
    print(f"$ artifact {path}", flush=True)
    published = _publish(path, name)
    # The next task here that depends on it need not fetch it back from the boss.
    files = _inside("artifact()")
    if files.get("task") and os.path.isfile(published):
        _remember(_last(files, files["task"], name), Path(published))


def _last(files: dict, task: str, name: str | None) -> Path | None:
    """Where this worker keeps the latest copy it had of artifact `name` of `task` in this
    pipeline, whichever run's: offered to the boss, which sends nothing if it is the same."""
    if not (files.get("downloads") and files.get("pipeline") and files.get("boss")):
        return None
    import hashlib

    where = [files["boss"], files.get("boss_address"), files["pipeline"], task, name]
    key = hashlib.sha256(json.dumps(where).encode()).hexdigest()
    return Path(files["downloads"], "last-" + key)


def _remember(last: Path | None, file: Path) -> None:
    if last is None:
        return
    try:
        last.mkdir(parents=True, exist_ok=True)
        new = last / f".{os.urandom(8).hex()}"
        os.link(file, new)
        new.replace(last / file.name)
        for other in last.iterdir():
            if other.name != file.name and not other.name.startswith("."):
                other.unlink(missing_ok=True)
        os.utime(last)
    except OSError:
        pass  # Only a saving: the next fetch downloads it whole.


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


def get_artifact(*, pipeline: str, task: str, name: str, run: str) -> Path:
    """Where artifact `name` of task `task` in another run of `pipeline` is on this worker: the
    newest run in which the task passed and published it (run=LATEST), or a run picked by its
    id, like "6dfde7". Any pipeline, this one included. Earlier runs may have had other tasks, so
    everything is named by strings. For a file of this run, use depends().
    """
    what = f"{name} of {pipeline} {task}"
    files = _task_files(f"Can't get artifact {what}")
    url = f"{files['boss']}/api/pipeline/{pipeline}/run/{run}/artifact/{task}"
    return _fetch(files, url, [pipeline, run, task], name, what)


def _task_files(cant: str) -> dict:
    files = _inside("depends() or get_artifact()")
    if files["boss"] is None:
        raise LookupError(
            f"{cant}: this task runs alone, outside any run (dispatch), so there is no boss to"
            " ask."
        )
    return files


def _kept(files: dict, url: str, name: str | None) -> Path | None:
    """Where the worker keeps artifact `name` of the task at `url` for its later tasks, or None
    when it is not kept: one asked for by LATEST, or by the first digits of a run id, which may be
    another run's next time. Without a name, the directory holds the task's only artifact, under
    its own name."""
    downloads = files.get("downloads")
    run = urllib.parse.urlsplit(url).path.split("/")
    run = run[5] if run[2] == "pipeline" else run[3]
    if downloads is None or (run != files["run"] and not _RUN_ID.fullmatch(run)):
        return None
    import hashlib  # here, as http.client below

    # The address too: over HTTPS the url names the boss, which another boss may be called as well.
    key = f"{url} {files.get('boss_address') or ''}"
    kept = Path(downloads, "artifact-" + hashlib.sha256(key.encode()).hexdigest())
    if name is not None:
        return kept / name
    names = [n for n in os.listdir(kept)] if kept.is_dir() else []
    return kept / names[0] if len(names) == 1 else kept / "only"


def _fetch(
    files: dict, url: str, source: list[str], name: str | None, announce: str | None
) -> Path:
    """Downloads artifact `name` of the task at `url`, or its only one, from the boss (`files` says
    where it is) into this task's inputs, once. `source` names the directory it goes to; `announce`
    says what it is, to log which run it came from."""
    for part in [*source, name or "only"]:
        if not _ARTIFACT_NAME.fullmatch(part):
            raise ValueError(f"{part!r} is not a pipeline, run, task or artifact name")
    directory = Path(files["dir"], "inputs", ".".join(source))
    if name is not None:
        url = f"{url}/{name}"
        if (directory / name).is_file():
            return directory / name
    kept = _kept(files, url, name)
    if kept is None:
        return _download(files, url, directory, name, announce, None)
    import fcntl

    # One download per artifact at a time on this worker: tasks on its other slots wait here, and
    # then find it. The lock goes when the file closes, even if the task dies.
    kept.parent.parent.mkdir(exist_ok=True)
    with open(kept.parent.parent / f".{kept.parent.name}.lock", "a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        kept = _kept(files, url, name)
        if kept is not None and kept.is_file():
            # Another task on this worker fetched it already: copied, so what this task writes to
            # its copy stays its own.
            directory.mkdir(exist_ok=True)
            shutil.copyfile(kept, directory / kept.name)
            os.utime(kept.parent)
            return directory / kept.name
        last = _last(files, source[1], name) if source[0] == "this-run" else None
        return _download(files, url, directory, name, announce, kept, last)


# The run views are drawn for. Set by the glue script; None outside views.
_run: dict | None = None

# Where views ask the boss for logs, and glue answers. Set by the glue script: stdout is stderr.
_answers = sys.__stdout__


def view(wide: bool = False):
    """Mark a function of the pipedef as a view of its runs, shown on a run's results page.

    It is called with the run, a dict as GET /api/run/<id> gives it (its state, and its
    tasks with each one's name, state, started and ended), and returns a Plotly figure: a dict
    of `data` and `layout`, which needs nothing installed, or a plotly.graph_objects.Figure where
    plotly is. Or it returns embed(...), to show an HTML artifact, or None, to show nothing.
    log() reads a task's log. `wide` gives the view the page's whole width rather than a column
    of it.
    """

    def decorator(fn: Callable[[dict], Any]):
        fn.bettertest_view = wide  # ty: ignore[missing-attribute]
        return fn

    return decorator


def _run_task(task: Callable[..., None]) -> dict:
    """The run's record of `task`, a task of this pipedef."""
    if _run is None:
        raise RuntimeError("only a view can read the run it is drawn for")
    name = _name(task)
    for task_run in _run["tasks"]:
        if task_run["name"] == name:
            return task_run
    raise LookupError(f"run {_run['id']} has no task {name}")


def log(task: Callable[..., None]) -> str:
    """The log of `task` in the run the view is drawn for."""
    task_run = _run_task(task)
    # To the boss, which answers on stdin: see glue.py.
    print(
        json.dumps({"log": task_run["id"]}),
        file=_answers,
        flush=True,
    )
    return json.loads(sys.stdin.readline())


def embed(task: Callable[..., None], *, name: str) -> dict:
    """What a view returns to show HTML artifact `name` of `task`, like a test report, on the
    results page, in a frame of its own."""
    task_name = _run_task(task)["name"]
    _artifact_name("embed()", name)
    return {
        "page": f"/api/run/{_run['id'] if _run else ''}/artifact/{task_name}/{name}"
    }


def _download(
    files: dict,
    url: str,
    directory: Path,
    name: str | None,
    announce: str | None,
    kept: Path | None,
    last: Path | None = None,
) -> Path:
    """Fetches the artifact at `url` into `directory`, and into `kept` for later tasks when it is
    kept."""
    # Here, not at the top: most tasks never get here, and importing these takes 25 ms.
    import http.client
    import socket
    import ssl

    parsed = urllib.parse.urlsplit(url)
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
    # A copy of its own first, so the bytes offered are the bytes used.
    held = directory / ".held"
    held_name = None
    try:
        if last is not None and last.is_dir():
            import hashlib

            held_name = next(n for n in os.listdir(last) if _ARTIFACT_NAME.fullmatch(n))
            directory.mkdir(exist_ok=True)
            shutil.copyfile(last / held_name, held)
            with open(held, "rb") as f:
                digest = hashlib.sha256()
                while chunk := f.read(1 << 20):
                    digest.update(chunk)
            headers["If-None-Match"] = f'"{digest.hexdigest()}"'
    except (OSError, StopIteration):
        held_name = None  # Gone meanwhile.
    connection.request("GET", parsed.path, headers=headers)
    response = connection.getresponse()
    same = response.status == 304 and held_name is not None
    if response.status != 200 and not same:
        # The boss says why it has no such file. Its message is the whole story.
        raise LookupError(response.read().decode())
    # The boss says what a task's only artifact is called.
    fetched = name or response.headers["bettertest-artifact"]
    path = directory / fetched
    directory.mkdir(exist_ok=True)
    # The file appears under its name only once complete, so a half download is never used.
    partial = path.with_name(f".{path.name}.partial")
    if same:
        response.close()
        held.replace(partial)
    else:
        held.unlink(missing_ok=True)
        with response, open(partial, "wb") as f:
            shutil.copyfileobj(response, f)
        # http.client ends a body cut short as if it were whole: what is left of its length says so.
        if response.length:
            partial.unlink()
            raise ConnectionError(
                f"the download of {fetched} was cut short, {response.length} bytes missing"
            )
    if kept is not None:
        # For the next task on this worker that asks for it, under a hidden name until complete.
        kept = kept.parent / fetched
        kept.parent.mkdir(exist_ok=True)
        partial.replace(kept)
        shutil.copyfile(kept, partial)
        os.chmod(kept, 0o666)
        _remember(last, kept)
    partial.rename(path)
    if announce:
        run = response.headers.get("bettertest-run", "").replace("-", "")[:6]
        print(f"got {announce} from run {run}", flush=True)
    return path


def views_json() -> str:
    """What every view of the pipedef shows of the run, as JSON for the results page. A view that
    fails shows why instead, and the others still show."""
    import traceback  # here, not at the top: tasks never need it

    views = []
    for name, fn in _pipedef.items():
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
