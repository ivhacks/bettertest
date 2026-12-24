TODO: non-slop human rewrite of README

<img src="brand/logo_assets/bettertest-gradient.svg" alt="" width="96">

# bettertest

CI that doesn't suck. One binary, pipelines written in real Python, a web UI that shows green and red
instantly. No YAML.

- **One file.** The binary carries everything: the Python library, the web UI, the database. It is
  fully static, so it runs on any x86-64 or ARM64 Linux, whatever the distro.
- **Root and internet are optional.** The usual install is a package, with root, and most pipelines
  use the internet. But it can also run as an ordinary user, on ports above 1024, keeping its history
  in `/var/tmp/bettertest`, and be stood up in an airgapped room from a flash drive.
- **Pipelines are Python.** Real code, real IDE support. A task can run in a container, in a VM
  (x86 or ARM, emulated or not), or straight on a machine, to toggle a GPIO pin or talk to a rig.

## Try it

On Linux, with python3 and curl (docker only when a task asks for a container):

```sh
curl -fsSL "https://bettertest.dev/install.sh?arch=x86_64" | sh
```

That downloads the binary, installs it to `~/.local/bin`, and runs boss and worker together on an
example pipeline. It prints the boss UI at `http://[::1]:7357` and the worker at
`http://[::1]:7358`. On ARM64, use `arch=aarch64`.

## Five minutes

Two machines: a **worker** that runs tasks (it needs python3, and docker for containers; VMs need only KVM, the binary carries its own qemu) and a **boss**
that serves the web UI and decides what runs where (it needs python3, and git for repos). Copy the
binary for your machines (x86_64 or aarch64, from the [releases page](https://github.com/ivhacks/bettertest/releases), or built as below) onto both.

```sh
# on the worker
nohup ./bettertest worker > worker.log 2>&1 &

# on the boss
nohup ./bettertest boss pipelines/ > boss.log 2>&1 &

# once: tell the boss where the worker is. The pipelines here ask for labels (x86, arm, …).
# The worker answers only a boss that shows it its key, /var/tmp/bettertest/worker-key on the
# worker's machine: copy that file here as worker-key (or use New Worker on the workers page). A
# pipedef that names this url enrolls the worker by itself, but it still needs its key.
printf '{"url":"http://worker-host:7358","key":"%s"}' "$(cat worker-key)" |
  curl -X POST http://boss-host:7357/api/add-worker -H 'content-type: application/json' --data @-
```

Open `http://boss-host:7357`. Starting them again after a reboot is the machine's job: the packages
below install systemd units that do it, or use whatever your machines already use.

To run the pipelines of a git repo on every push, give the boss the repo instead of a directory, and
point the forge's push webhook (Forgejo or Gitea) at `http://boss-host:7357/api/push-hook`. Put the
repo url, with the credentials the boss fetches with, in a file only you can read, so they never show
in the process list:

```sh
echo http://ci:TOKEN@forge-host:3000/team/app.git > sources.txt && chmod 600 sources.txt
nohup ./bettertest boss --sources sources.txt > boss.log 2>&1 &
```

The repo's pipelines are its `.bettertest/*.py` files. Each run tests one commit and reports its
result back to the forge as a commit status.

## A pipeline

`.bettertest/app.py` is the pipeline `app`:

```python
import subprocess

from bettertest import Labels, Stage, artifact, copy, get_artifact_this_run, run, task


class Label(Labels):
    x86 = "x86"


IMAGE = "debian:trixie"


class Build(Stage):
    # Each task gets its own container; the tasks of a stage run at the same time. The task's
    # Python runs on the worker, in a checkout of the commit: copy() into the container what the
    # commands there need. labels are what a worker must have; the boss picks one that has them.
    labels = (Label.x86,)

    @task(image=IMAGE, timeout=1800)
    def package():
        subprocess.run(["tar", "-czf", "../src.tgz", "."], check=True)
        copy("../src.tgz", "/src.tgz")
        run("mkdir /src && tar -xzf /src.tgz -C /src && cd /src && make dist")
        artifact("/src/dist/app.tar", name="app.tar")


class Test(Stage):
    # Stages run one at a time, top to bottom; a failed one skips the rest.
    labels = (Label.x86,)

    @task(image=IMAGE)
    def smoke():
        copy(get_artifact_this_run(Build.package, name="app.tar"), "/tmp/app.tar")
        run("tar -xf /tmp/app.tar -C /opt && /opt/app/bin/app --version")
```

For IDE support (completion, types, no red squiggles under `from bettertest import ...`), install
the library into a venv, editable. For the pipedefs in this repo, once after cloning:

```sh
uv sync                  # .venv at the repo root, with pylib/ installed editable
# or, without uv:
python3 -m venv .venv && .venv/bin/pip install -e pylib
```

For pipedefs in another repo, install the library into a venv at that repo's root. For example, for
`~/soundslurp/.bettertest/soundslurp.py`, with bettertest cloned to `~/bettertest`:

```sh
cd ~/soundslurp
uv venv && uv pip install -e ~/bettertest/pylib
# or, without uv:
python3 -m venv .venv && .venv/bin/pip install -e ~/bettertest/pylib
```

Open `~/soundslurp` itself in the editor, not a directory inside it, and keep `.venv` out of git.
The install is editable, so a `git pull` in `~/bettertest` updates the completion too.

Editors find `.venv` at the repo root by themselves (Zed, VS Code, PyCharm); if one does not, pick
`.venv/bin/python` as its Python interpreter. On a worker nothing is installed: the binary carries
the library.

A stage is a step, not a group: put each task in the first stage after everything it needs, and
it runs as soon as it can.

- `@task(needs=[Build.backend])`: a failed stage skips the stages below it, but a task that names
  what it needs (tasks of earlier stages) still runs in its turn if all of that passed. A lint
  failure in Build no longer hides the results of tests that only need the build.
- `cache("cargo", key_files=["Cargo.lock"], path="/root/.cargo/registry")`, early in a task body,
  keeps that directory of the task's container on the worker for later tasks, keyed by the name
  and the key files' contents. Tasks with the same key share it at once, so use it for tools that
  lock their own cache (cargo, npm, pip). Old keys are not pruned.

- `@task(vm="https://cloud.debian.org/images/cloud/trixie/latest/debian-13-genericcloud-amd64.qcow2", labels=[Label.x86])` runs a task in a VM. The URL is the image's own; the worker downloads it.
- `@task(labels=[Label.arm])` picks any connected worker that has that label. Declare labels once
  in the pipedef: `class Label(Labels): arm = "arm"`. The boss chooses at random among enrolled
  workers whose labels cover the task. A task can instead name one worker by url
  (`@task("http://worker-host:7358")`); the boss runs it there. Workers take more
  labels when started: `./bettertest worker --label gpu`.
- A task with no image and no vm runs straight on the worker.
- A worker runs one task at a time, since it may have hardware on it that two tests at once would
  break. Plain compute takes more: `./bettertest worker --tasks 8`.

A VM or container can outlive a stage. Declare it once, and tasks in several stages use it, each
finding it as the stage before left it:

```python
from bettertest import Labels, Sandbox, Stage, reboot, run, task


class Label(Labels):
    x86 = "x86"


DEBIAN = Sandbox(
    labels=[Label.x86],
    vm="https://cloud.debian.org/images/cloud/trixie/latest/debian-13-genericcloud-amd64.qcow2",
)


class Install(Stage):
    @task(sandbox=DEBIAN)
    def debian():
        run("sudo apt-get install --yes /tmp/app.deb")


class Reboot(Stage):
    @task(sandbox=DEBIAN)
    def debian():
        reboot()
```

A stage can also share one container among its tasks, for tasks so small that starting a
container each would take longer: set `labels`, `image` and `parallel = True` on the stage.

`artifact()` publishes a directory too; the boss serves its files as they are, an HTML report
included.

Browser tests with Playwright show on their task's page. With `trace: "on"` in the Playwright
config, publish the report its html reporter wrote:

```python
@task(image="mcr.microsoft.com/playwright:v1.65.1-noble", labels=[Label.x86])
def e2e():
    run("cd /src/e2e && npx playwright test || true")
    playwright("/src/e2e/playwright-report")
```

Clicking the task, in the grid or in its run's results, opens Playwright's trace viewer at its
first failed test (or its first test): the timeline, its actions, the page as each left it, in the
task's page with the log under it. The report is the page's, not an artifact.
`pipedefs/playwright.py` is a whole pipeline. The boss serves artifacts on a port of their own,
7359 (`--artifact-port`), which browsers have to reach as well, and the trace viewer needs the
boss over HTTPS, or a browser on its own machine: browsers run the viewer's service worker nowhere
else.

Secrets (API keys, tokens) live on the boss, on its Secrets page, which a logged-in admin sees.
A task names the ones it needs, `@task(secrets=["API_KEY"])`, or a stage for all its tasks
(`secrets = [...]` in its class), and gets only those: a read-only YAML file of its own,
`NAME: "value"` a line, at `/run/secrets/<task id>.yaml` in its container or vm (on the worker,
for a task with no sandbox), which `BETTERTEST_SECRETS` names and which goes once the task ends. Every line is JSON
too, so a sandbox without PyYAML reads it with the standard library:

```python
import json, os
lines = open(os.environ["BETTERTEST_SECRETS"]).read().splitlines()
secrets = json.loads("{" + ",".join(lines) + "}")  # or yaml.safe_load(open(...))
```

The values show as `***` in the task's log. A secret the boss does not have fails the task, naming it.

Enroll a worker once (`POST /api/add-worker` with its url and key, or New Worker on the workers
page) before the first run. On one machine that url is `http://[::1]:7358`. The key is in
`/var/tmp/bettertest/worker-key` on the worker's machine: the worker answers nobody who does not
show it. `unified` gives its own worker's key to its boss by itself. The worker advertises `x86` or
`arm` itself.

`bettertest dispatch app.py --stage Build --task package --worker http://[::1]:7358` runs one task
from your laptop, with no boss. It reads the worker's key from `--worker-key FILE`, a copy of the
worker's `worker-key` (that file itself unless told otherwise). Dispatch has no pool. `--worker` picks for a task that only has
labels, and overrides a worker url the pipedef names.

## The web UI

- **The grid:** one row per run and one column per task, with every pipeline as a tab. The red X
  before a running run's id cancels all of it.
- **The task log:** live as it runs, with restart buttons for the run, the stage or the task, and
  the trace of the task's failed Playwright test above it.
- **Workers:** which ones are up, how busy, and what they are running.
- **Settings:** how long to keep logs and artifacts, and whether the boss speaks HTTPS.
- **Users:** who may do what, and how each logs in.
- **Secrets:** once logged in, the values tasks get by name, which no page shows again.

## Users

Until you lock it down, everyone is the **logged out** user, which starts as admin: a fresh boss works
with no accounts at all. To lock it down, add an admin with a password on the users page, then lower
logged out (to `read`, or to `none` so that everything needs a login). Roles are `read`, `write` (start
runs, add workers) and `admin` (settings and users).

People log in with a password, or without one:

- **Client certificates** (HTTPS only): New Certificate on a user's row gives a file to import into
  the browser, which is then that user on every visit.
- **Passkeys** (HTTPS, or at localhost): Add Passkey in the header, then Log In With Passkey.

Scripts use an API token (New Token on the user's row) as `Authorization: Bearer <token>`. So does
the forge: once logged out is below `write`, add a user for it with `write`, make it a token, and put
`Bearer <token>` in the webhook's Authorization Header field. Running tasks get a token of their own,
so a locked-down boss still runs its pipelines.

## HTTPS

Off by default. Give the boss a certificate your machines already trust, usually from your site's own
CA, and it speaks HTTPS, and only HTTPS, on the same port:

```sh
nohup ./bettertest boss --cert boss.crt --key boss.key pipelines/ > boss.log 2>&1 &
```

## Packages

With root, `bettertest_<version>_amd64.deb` and `bettertest-<version>-1.x86_64.rpm` (and their ARM64
twins) install the binary and systemd units for boss and worker.

## Building

```sh
./build.sh       # the static binary for this machine, in target/<arch>-unknown-linux-musl/release/
./deb.sh         # the .deb of that binary
./rpm.sh         # the .rpm of that binary
./release.sh     # everything a release ships, x86_64 and aarch64, in dist/<version>/
cargo test
```

Building needs Rust with the musl and wasm32 targets, trunk, musl-gcc, and the Perl modules
OpenSSL's build uses; see "Development" in [AGENTS.md](AGENTS.md). AGENTS.md is the whole design:
how runs, sandboxes, live updates and the API work, and why.

## License

MIT. See [LICENSE](LICENSE).
