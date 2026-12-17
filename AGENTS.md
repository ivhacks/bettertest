# bettertest

CI that doesn't suck. One binary, pipelines written in real Python, a web UI that shows green and red instantly. No YAML.

## Problem

AI generates code faster than humans can verify it. YAML CI is slow, complex, and built for human operators. Tests are the only formal spec that matters: they say what the code does in a form people can actually read. Code can be slop — AI slop, legacy slop — as long as tests pass. That is the leverage point. Fearless refactoring, AI-generated code shipped now and cleaned later, a decade of spaghetti modernized, all of it only works if tests exist and they run.

AI writes correct tests more reliably than correct code, and humans verify tests more easily than code. bettertest exists to make running those tests trivial, everywhere, forever.

## Mode: shipping

bettertest was a learning project; it is now a product we are trying to launch. Speed is the only moat.

- Agents write the code. Ship complete, working changes fast, with verification evidence. Don't ask permission for things this file already settles.
- Speed never buys a crash, a root requirement, or a broken intern test. Those rules below are not negotiable; everything else is.
- Prefer the smallest change that fully solves the problem, merged today, over the perfect one next week. Iterate in public on master.

## Glossary

- **pipeline** — one pipedef file, named after the file (`helloworld.py` → `helloworld`).
- **pipedef** — a Python file that defines a pipeline. Imperative, real code with real IDE support.
- **stage** — a `class X(Stage)`: a step, not a group. A stage exists only to separate tasks that have to run after the ones above them. Tasks that can run together belong in the same stage, shared sandbox included (`parallel = True` is still one stage); one stage per task runs them one after another. Stages run one at a time, top to bottom, in the order the pipedef defines them; once one fails, the rest are skipped. A stage holds every task that can run at that point, whatever it is about: what a task needs comes from an earlier stage, and nothing else decides where it goes. Debian and Fedora are not stages; Install, Reboot and Check are, each with a Debian and a Fedora task.
- **task** — an `@task(...)` method in a stage. A stage's tasks run in parallel, each in its own sandbox, unless they share one: the stage's (then one at a time, in order, or all at once with `parallel`), or a `Sandbox` of the pipeline's that lives across stages. A task is the unit of dispatch: its whole body runs on one worker.
- **run** — a noun, never a verb: one execution of a pipeline. Shown by its 6-digit short id (`6dfde7`), like a git hash. Runs are started and restarted, in the UI, the API and the code alike (New Run, Restart Task, `POST /api/restart/...`).
- **boss** — serves the UI and API, owns history, decides what runs where.
- **worker** — a machine that runs tasks: plain compute with docker, or a hardware fixture (robot arm, PCBA rig, GPIO). Workers are test fixtures, not dev machines.
- **sandbox** — a container or VM a task runs in. Started and stopped separately from tasks.
- **artifact** — an immutable file stored on the boss, published by a task with `artifact()` (build outputs, screenshots). Nothing is uploaded to the boss by hand. A sandbox image is not one of these: the pipedef names the image, and the worker pulls it.

## Product principles

- **One binary.** The flash drive holds one file. Python library, glue script and frontend travel inside it (`include_str!`, `rust-embed`).
- **Fully static.** The binary links nothing from the machine: no libc, no libssl, nothing (`ldd`: "not a dynamic executable"). It runs on any x86-64 or aarch64 Linux (one binary per architecture) whose kernel Rust supports, whatever the distro or its age. Built for the musl target, with sqlite and OpenSSL compiled in.
- **Platforms.** Officially supported targets, the machines bettertest runs on: 64-bit x86 Linux, 64-bit ARM Linux, Apple silicon macOS, 64-bit x86 Windows. Officially supported build platforms: x86 Linux and ARM Linux, and each of them must be able to build bettertest for every target. Cross-building uses zig as the C compiler (`cargo zigbuild`), which brings the C toolchain and libc headers for every target in one directory, without root.
- **Trust the machine's CA certificates.** bettertest may run on a corporate machine whose infosec team intercepts TLS with their own CA, installed in the system trust store. HTTPS must verify against that store, found at runtime (e.g. `/etc/ssl/certs/ca-certificates.crt`), never against roots baked into the binary. That is why TLS is OpenSSL (vendored, statically linked) through reqwest's `native-tls-vendored`, not rustls with bundled roots.
- **The pipedef is the source of truth** for pipeline structure. Nothing else introspects task names.
- **Pipedef code runs on the worker, natively** (not in a container), because a test may need to toggle a GPIO pin or talk to a serial bus. The worker handles isolation through sandboxes. A buggy pipedef can break its worker, never the boss.
- **Workers are disposable.** Workers join and leave the pool often, and may be wiped at any time. Nothing may rely on a worker keeping state between tasks. Once a worker finishes a task, the boss preserves whatever output and state of that task matters (logs, result files, build outputs); the worker knows only which files it produced, not how they will be used.
- **Push only.** HTTP POST one way, SSE the other. No polling anywhere, ever. No websockets. Everything stays inspectable with curl and mitmproxy.
- **Workers know the boss's address and can call boss APIs.** A worker learns it from the incoming API call: the boss's IP is the peer address of the `start-task` connection, and the boss port is `--boss-port` (7357 unless told otherwise), sent in that same form because TCP's source port is not the listen port. Those details persist on the worker for as long as that task runs, so the task calls the boss directly (e.g. `get_artifact()` is one GET). Never relay worker→boss requests through the task's SSE stream or invent callback schemes.
- **No environment variables.** Config is, in order of preference: nothing, code, the db, a URL, a cookie, a CLI arg. Never `std::env`, `os.environ`, `$FOO`.
- **Rootless.** Nothing needs sudo: no `/opt`, no `/etc`, no systemd units, no ports below 1024, no registry daemon config, no network bridges. The .deb is an extra for machines where root is available, never a requirement.
- **UI:** as few pages as possible (pipeline grid, task log, workers, settings, users, secrets). Fast enough that latency is never noticed. Keyboard navigable. The page never scrolls, not even sideways on a 320px phone; only content regions do. On touch screens every link, button and field takes a tap anywhere in 44×44px; a grid row is 44px tall, and a grid cell takes taps across its whole column. On a phone a task's column would be a few pixels, too narrow to tell apart or aim at, so there each stage is one column, all as wide as each other and never under 44px, and one cell stands for its tasks: the one most in need of a look (failed, then running, pending, skipped, passed). Where the stages do not all fit across one line that way (six or more at 320px, five with a desktop's scrollbar lane, seven or more at 390; the 12/12 QA found cells 39px wide at 320px), the grid drops the stage names (a pipeline yet to run keeps them, wrapped onto more lines) and each run is one cell, the row's width past its id and 44px tall, the color (and pulse) of its worst task, which opens the run's results: wrapped onto more lines (#94), 41 stages put 1,330px of names before the first run at 320px and each run on nine lines of cells nothing labelled. The grid is a size container on a phone, and `grid` writes the width under which its stages give way (`57 + 46 × stages` px) into its own style rule; `run_row` always writes the run's cell, hidden unless that rule shows it, so the rows never depend on the width. Every cell takes taps across its column and the row's full height, and opens its task (or, the run's cell, its run). A touch screen wider than a phone shows every task, whose columns can be narrower: there a failed cell stands the row's full height and takes taps 44px across, over its neighbours. Sharp square corners. Green good, red bad.
- **Builds cache, tests don't.** A build caches with `cache()`, never a test.
- **Dev workflow:** a developer reserves a worker and runs `bettertest dispatch` from their laptop against it. Same code path as the boss, no daemon, no UI, no db. The worker can't tell the difference.

## The intern test

This is the deployment bar. If this person cannot get bettertest working, the design failed.

An intern on a classified project is tasked with standing bettertest up. They have never heard of it. They are on two hours of sleep. They have about four hours. They are handed a flash drive containing **the bettertest binary** and a handwritten word doc from the previous intern: a brief of what CI/CD is, and some commands that should work. They walk into an airgapped SCIF. No internet. No AI. No GitHub. No PyPI. No crates.io. No phone-a-friend.

There are two machines: one will be the worker, one will be the boss. They have to set it up.

Consequences, all load-bearing:

- This is not a "quick test deploy." This **is** production. The program will run it with zero intervention for the next five years, well after both interns are gone. No follow-up hardening, no "we'll put the db in the real place later," no babysitting. If it needs a grown-up to finish the job, the design failed.
- Neither intern has sudo. They cannot mkdir in `/opt` or `/var/lib`, cannot install a systemd unit into `/etc`, cannot bind 80/443. Boss and worker run on **unprivileged ports** (>1024). If a step needs root, rewrite the product, not the intern.
- The database has to **survive reboot**. `/tmp` is tmpfs on Fedora — gone. If intern 2 walks in after a reboot and history is empty, the design failed.
- The flash drive holds **one file** (the binary), not a source tree, not a wheel, not a venv. Copy it onto both machines. The word doc's commands then work.
- Python 3.10 or newer, `sh` and docker are assumed present, and nothing else: VM tasks need no qemu, firmware, e2fsprogs or ssh, which travel inside the binary (see Machines). **Installing the bettertest Python package is not.** There is no pip, no `uv`, no `PYTHONPATH` at a checkout that does not exist.
- The Python library, parse script and start-task harness travel **inside the binary** and/or **over the wire at dispatch time**. A worker that has only the OS, docker, Python and this binary can execute pipedefs.
- No compile-time filesystem paths (`CARGO_MANIFEST_DIR`, repo-relative pylib, etc). The intern is not in the repo.
- The word doc is the UI of enrollment. If a step requires a tool they don't have or a site they can't reach, rewrite the product, not the intern.
- Intern 1's shift ends. Intern 2 logs into **the same machine as a different unix user** and runs the same commands. It Just Works. No `chown`, no `permission denied`, no "this directory is owned by intern1". If intern 2 cannot kick a run, read logs, or start the binary because intern 1 exists, the design failed.
- The sqlite file intern 1 created (and its `-wal` / `-shm` siblings) **must be writable by intern 2**. Files are **`0666`**, directories **`0777`**, set explicitly because umask would make them 644/755. sqlite gives `-wal`/`-shm` the db file's mode, so a 0666 db covers all three.

### Machines

What a worker's machine must be for the binary to run VM tasks, and nothing more:

- **Linux 4.5 or newer**, x86-64 or aarch64. That is qemu's floor for KVM (it refuses an older kernel's KVM, "Please upgrade to at least kernel 4.5"); the rest of the binary needs 3.2.
- **KVM the user may open**: `/dev/kvm` exists (the CPU's virtualization extensions on, in the firmware, and the `kvm_intel` or `kvm_amd` module loaded, as every distro does) and is read-write for the user, through the `kvm` group or the mode the distro gives it. A worker that is itself a VM needs nested virtualization from its host. Without KVM, VMs still run, emulated and slowly.
- Docker only for tasks with an `image`.

The binary carries static qemu (`qemu-system-x86_64`, `qemu-system-aarch64`, `qemu-img`) with its firmware (SeaBIOS and edk2 for arm), e2fsprogs' `debugfs` and `e2fsck`, and OpenSSH's `ssh`, `scp` and `ssh-keygen`, all built from source by `tools.sh`. The worker writes them out on start into `/var/tmp/bettertest/tools/<version>/` (0777, programs 0755), once per version of them, and calls them by that path, never through `PATH`.

**Enforced** by the Install stage's `intern` task in `.bettertest/bettertest.py`: a fresh Debian 13 cloud VM, the `qemu-img` its image ships purged and no qemu or docker present, gets only the binary and `pipedefs/vm.py`. A new user without sudo, in the `kvm` group, with `PATH` holding only `python3` and `sh`, runs `bettertest unified vm.py`, and the run's VM task (nested in that VM) has to pass. `ldd` has to call the binary and each tool it unpacked "not a dynamic executable". `core/test/tools.rs` checks every tool runs and has no interpreter or dynamic section.

## Scale

Assume bettertest runs nonstop for five years at a company with thousands of compute nodes and thousands of employees using it. Nothing may grow without bound in memory or on the wire: a pipeline with two million events in its history still loads with one bounded snapshot (the newest `RECENT_RUNS` runs), never by replaying history. Pick designs that stay correct and cheap at that size, even when the demo has three runs.

## Architecture

### Binary

`bettertest` with clap subcommands:

- `boss [--sources FILE] [--cert C --key K] [--boss-port N] [--artifact-port N] <pipedef, directory or repo url>...` — `:7357` ("test" in leetspeak) unless `--boss-port` says otherwise, and the files tasks published on `:7359` unless `--artifact-port` says otherwise (see Artifacts' origin). HTTPS with `--cert`/`--key`, plain HTTP without (see HTTPS). `--sources` reads more sources from a file, one per line (`#` comments): the place for repo urls with credentials, so they never show in the process list. One pipeline per pipedef file; a directory stands for every `*.py` in it, read at startup (no pipedefs is fine); a git repo url (`http://user:token@host/owner/name.git`) for every `.bettertest/*.py` on its default branch. See Repos. Keeps each pipeline parsed in memory, so a page load starts no python and reads no pipedef: it parses every pipeline at startup, a repo's again whenever it is fetched (startup, a push, "new run"), and a pipedef file's again once the file changed (a page load compares its modification time and size, a stat). A run reads its pipedef fresh. So edits show up without a restart. A run: stages one at a time, top to bottom; a failed stage skips the rest.
- `worker [--label L]... [--tasks N] [--worker-port P]` — `:7358` unless `--worker-port` says otherwise. Runs tasks and their sandboxes, at most `N` at once (1 unless told otherwise: a worker with hardware on it can rarely run two tests at the same time). Its labels are its architecture's (`x86`, `arm`) plus each `--label`. On start, removes containers and VMs a crashed worker left behind. Measures its memory and disk, and frees disk when it runs low (see Worker upkeep). It serves meanwhile: a container whose process the kernel holds in uninterruptible sleep (a hung filesystem write) cannot be killed, and docker tries for 12 s before it says so. On SIGTERM, tells the boss before its tasks end (see Restarting the boss or a worker).
- `dispatch <pipedef> --stage S --task T [--worker URL]` — runs one task on its worker (`--worker` for one that picks by labels, or to override the url the pipedef names) with no boss (in its stage's sandbox, if the stage has one), prints the log, exits 0 on pass and 1 on fail.
- `parse <pipedef>` — prints the pipedef's stages and tasks as JSON. Touches no worker.
- `unified [--sources FILE] [--cert C --key K] [--boss-port N] [--worker-port P] <pipedef, directory or repo url>...` — boss and worker in one process (`tokio::select!`, so a SIGTERM that stops the worker stops the process). It takes the boss's arguments, the same ones (one definition for both), and the worker's port flag, with the same defaults. Enrolls that worker at `http://[::1]:<worker-port>` (plain HTTP even when the boss speaks HTTPS: the worker has no certificate; a task calls the boss back at the address that connection came from, on the boss's port). The same url already in the db, or added again, stays one row.

### Code map

```
Cargo.toml              workspace: shared, frontend, core; release profile (lto, z, abort, strip)
shared/src/lib.rs       bettertest-shared: wire types, Event, Live<S>, snapshots and their apply()
core/                   bettertest (the binary)
  build.rs              embeds frontend/dist with a gzip copy of each file that shrinks
  schema.sql            the db's schema, the only one there has ever been
  scripts/glue.py       python side of the language boundary
  src/main.rs           clap subcommands, lock() helper
  src/auth.rs           who may do what: roles per route, Argon2id passwords, session tokens, lockout
  src/boss/mod.rs       the boss: its state, router, live SSE, settings, embedded UI
  src/boss/runs.rs      starting, running, cancelling and restarting runs; run and task pages' API
  src/boss/workers.rs   the connection to each worker, and which worker a task runs on
  src/boss/users.rs     who a request is, logins (passwords, certificates, passkeys), users page
  src/boss/secrets.rs   the secrets page's API: names to list, values to set, never to read back
  src/boss/artifacts.rs the artifacts tasks publish
  src/client.rs         talking to workers; shared by boss and dispatch
  src/db.rs             sqlite: open (a new db gets schema.sql), runs/stages/tasks/log lines
  src/dispatch.rs       dispatch and parse subcommands
  src/passkey.rs        passkeys: webauthn-rs fitted to the boss (origin from Host, user handles)
  src/pipedef.rs        embeds pylib + glue, parse() via python3
  src/repo.rs           git mirrors of repos, git archive, commit statuses on the forge
  src/tls.rs            HTTPS for the boss: loading --cert/--key, the listener
  src/worker.rs         worker HTTP API, containers, docker-load artifacts, start-task, task files, sweeps
  src/vm.rs             rootless qemu VMs
  src/tools.rs          the static qemu, firmware, e2fsprogs and ssh the binary carries, unpacked
  src/workdir.rs        /var/tmp/bettertest and its 0777/0666 permissions
  test/                 the tests of src/, one file per module they test
frontend/               bettertest-frontend: Yew/wasm, built by trunk, embedded in the binary
  src/main.rs           client-side routing (History API), who is logged in, live streams
  src/pages/            one Yew component per page: pipeline, task, workers, settings, users, secrets,
                        login
  src/passkey.rs        the browser's half of passkeys (WebAuthn's JSON forms)
  src/view.rs           pure view functions
  test/view.rs          their exact-HTML tests
  test/shell.py         playwright: the document burst, the shell staying put, Syeve beside it
  test/narrow.py        every page at phone widths in Playwright, against long_names.py's pipeline
  test/pipeline_page.py playwright: the pipeline page never scrolls sideways; how grid cells answer
  test/tap_targets.py   playwright: every page's hit areas at 320 and 390px, Chromium and WebKit; every
                        grid cell 44px square; too many stages for a phone are one cell a run
  test/navigation.py    playwright: the header's icons are one control; from any page opened cold, every
                        page shows without a request, in any order; they fit 320px and fill 1280px
  test/speed.py         Chromium timing the five pages against a real binary (cold, tabs, navigation);
                        the CI's Check stage runs it and charts each time against its limit
  style.css             the brand guide's tokens, type and cut corners
  assets/               fonts (with their OFL licenses), the mark, favicons, plotly; copied as they are
  fonts.py              the fonts in assets/: brand/variable/'s, with only the part of each axis the
                        UI draws in
  plotly/               build.sh: the plotly.js bundle in assets/ (bar, pie, indicator, table only)
brand/                  the brand guide: style_guide.typ (Typst source), style_guide.pdf built from it by
                        build.sh, and the logo files it describes; variable/, the fonts whole
pylib/src/bettertest/   the python library pipedefs import (Stage, task, run, copy, reboot, view)
pipedefs/               sample pipelines: helloworld (shipped in the .deb), random_time, weather,
                        artifact, vm, views, playwright
site/index.html         the homepage at bettertest.dev: Try now shows the install command; site/vercel.json
                        proxies /install.sh and /dl/ to real-live, so the command names bettertest.dev; site/phone.py
                        holds it to phones and its footer to core/Cargo.toml's version
.bettertest/            bettertest's own CI pipeline (bettertest.py) and the container its packages build in
packaging/              systemd units and sysusers.d entry, shared by both packages
  deb/                  control file and maintainer scripts
  rpm/bettertest.spec   spec file
frontend/build.sh       the one build of the frontend (trunk release) into frontend/dist
build.sh [arch]         frontend/build.sh, then the static binary for this machine's arch or the one given
                        (another arch cross-builds with cargo zigbuild)
deb.sh [arch]           packages build.sh's binary as target/debian/bettertest_<version>_<amd64|arm64>.deb
rpm.sh [arch]           packages it as target/rpm/bettertest-<version>-1.<x86_64|aarch64>.rpm
release.sh [version]    everything a release ships, both archs, into dist/<version>/ (see Releases)
deploy.sh <root@host>   puts build.sh's binary on a machine running the packages' services (see Development)
prettify.sh             clippy --fix, fmt, ruff, ty
```

Names: package = product slice (`bettertest`, `bettertest-shared`, `bettertest-frontend`). `use` paths swap `-` for `_`. Modules are `db`, `boss`, `worker`, not packages. No `-package` / `-crate` suffixes. The `core/` directory holds package `bettertest` because `core` clashes with Rust's standard library.

### Pipedefs

```python
import subprocess

from bettertest import Labels, Stage, copy, run, task


class Label(Labels):
    x86 = "x86"


IMAGE = "debian:trixie"


class Test(Stage):
    # Each task gets its own container; the tasks run at the same time. The task body runs on the
    # worker, in a checkout of the commit; commands in the container see only what is copied in.
    # labels are what a worker must have. The boss picks any enrolled worker that has them.
    labels = (Label.x86,)

    @task(image=IMAGE)
    def unit():
        subprocess.run(["tar", "-czf", "../src.tgz", "."], check=True)
        copy("../src.tgz", "/src.tgz")
        run("mkdir /src && tar -xzf /src.tgz -C /src && cd /src && cargo test")


class Deploy(Stage):
    # One shared container; the tasks run one at a time, in order, each building on the last.
    labels = (Label.x86,)
    image = IMAGE

    @task()
    def install():
        copy("dist/app.tar", "/tmp/app.tar")
        run("tar -xf /tmp/app.tar -C /opt")

    @task()
    def smoke():
        run("/opt/app/bin/app --version")
```

- `@task(worker=None, image=None, vm=None, arch=None, timeout=None, labels=(), needs=())`. A task names its `worker` by url, or the `labels` a worker must have. With labels and no url, the boss runs it on any connected worker whose labels are a superset of that set, chosen uniformly at random among the ones with a free slot. A worker gets no more tasks at once than `worker --tasks` says it takes; while every matching worker is full, the task waits for a slot (its log says so, and cancelling the run ends the wait). A freed slot goes to the oldest run waiting that can use it, so newer runs never hold up an older one, such as one the boss went on with after a restart. The worker refuses (409) a task beyond that too. Dispatch reports that and stops. The boss waits and tries again: its count of running tasks and the worker's can disagree for a moment after a task exits, and a dispatch may hold a slot the boss does not know about. A stage that shares a sandbox holds one slot from its first task until its sandbox has stopped. With no connected worker whose labels cover the task's (and none that went away so recently it may be restarting, see Restarting the boss or a worker), the task fails at once, naming the connected workers and their labels, and any worker whose label is a likely typo of one asked for (same but for case, or a letter or two off): on purpose, since waiting would be silent and likely forever. It is never placed on a worker that lacks a label it asked for. A worker's labels are its architecture's, `x86` or `arm`, plus any it was started with (`worker --label gpu`). Labels are members of the pipedef's one `Labels` subclass (`class Label(Labels): x86 = "x86"`, then `labels=[Label.x86]`), so the IDE flags a label the pipeline did not declare, and parse refuses anything else. A stage may set `worker` or `labels` for all its tasks. A task with neither, whose stage sets neither, is a parse error, unless it runs in a Sandbox (that sandbox names the worker or the labels). Naming a worker and giving labels is a parse error. `image` is a docker image name (`debian:trixie`) or the URL of a `docker save` tarball. `vm` is the URL of a qcow2 image, the one the distro publishes. Never both. Either way the pipedef names the image's own source: the worker fetches it, and the pipedef does not point it at the boss or at a cache. `arch` (`"x86_64"` or `"aarch64"`, a `Literal`) is the vm's architecture: the worker's own when left out, run at full speed with kvm; another one is emulated, slowly. `timeout` is how many seconds the task body may take (starting its sandbox does not count); then the caller hangs up, which kills the task, and the task fails with "timed out after 2.5s". Tasks in a shared-sandbox stage may set it too. `@task` returns a `staticmethod`.
- Stages run in the order they are defined, one at a time; a failed stage skips every stage below it, but for tasks with `needs`. That is all a stage is for. Tasks that can run together go in one stage, each in its own sandbox or together in one shared sandbox, and never one stage each: separate stages run one after another, and the first failure skips every stage below them, so a stage per task keeps none of them running past a failure either. Parallelism lives inside a stage: its tasks run at the same time, unless they share a sandbox with `parallel` left off. Setting `after` on a stage is a parse error.
- `@task(needs=[Build.backend])` names tasks of earlier stages (any other is a parse error) that a task needs. It still runs in its own stage, in its turn; but once an earlier stage has failed, it runs if every task it needs passed, and is skipped if any of them failed or was skipped. So a `fmt` failure in Build leaves the Test tasks that need only `Build.backend` running, and showing their results. A task without `needs` is skipped after a failure, as ever.
- A stage that sets `worker` or `labels`, plus `image` or `vm`, gives all its tasks one shared sandbox. Its tasks use `@task()` (setting their own is an error) and run in order; a failed one fails the stage, but the rest still run (a cancel, or a sandbox that will not start, skips them). Starting the sandbox shows in the first task's log, stopping it in the last one that ran. With `parallel = True` as well, they share the sandbox but run at the same time, each running its commands in it (through the container's command channel, or ssh for a VM): for small tasks, where starting a sandbox each would take longer than the tasks themselves. Each still holds a slot of the worker, so a worker that takes fewer at once runs them a few at a time; a failed one fails the stage but stops none of the others, and restarting one carries over its siblings. `parallel` on a stage without a sandbox is a parse error: other stages' tasks run at the same time anyway.
- `Sandbox(worker=..., labels=..., image=..., vm=..., arch=...)` at the top of a pipedef (`DEBIAN = Sandbox(...)`) is a sandbox that tasks of several stages share: `@task(sandbox=DEBIAN)`. The boss starts it on the worker it names, or on one whose labels cover `labels`, when the first stage that uses it comes up (it shows in that task's log), and stops it once the last stage that uses it is over, or when the run fails or is cancelled. So what one stage does to it the next finds: install in one stage, reboot in the next, check in the one after, with the same steps of other sandboxes alongside in each stage. Tasks of one stage in the same sandbox run one at a time, in the order they are defined, on one slot of its worker that each takes over from the one before, and a failed one fails the stage but the rest still run; different sandboxes run at the same time. Its name is the one the pipedef assigns it to. A Sandbox no task uses, a task in one that sets its own worker, labels, image, vm or arch, one with neither a worker nor labels, and one that is neither an image nor a vm are parse errors. A restart needs each sandbox it uses built up again, so it starts at the first stage that uses any of them, whole stages.
- `run(cmd)` executes a shell command inside the task's sandbox: through the container's command channel (see Sandboxes), or `ssh` for a VM. State carries between `run()` calls. It returns what the command printed on stdout (which goes to the log as well). A non-zero exit fails the task. With no sandbox, `run()` raises; use `subprocess` for host-side work.
- `copy(local, remote)` copies a file from the worker into the sandbox (`docker cp` / `scp`).
- `cache("cargo", key_files=["Cargo.lock"], path="/root/.cargo/registry")`, in a task body before anything writes `path`, keeps that directory of the task's container on the worker, for later containers there: it links `path` (absent or empty in the image) to `caches/<name>-<sha256 of the key files' paths and contents, from the checkout>`, under the worker's workdir (0777), which the worker mounts in every container at `/.bettertest-caches`. Containers only. Tasks with the same key at the same time share it read-write, so it is for tools that lock their own cache (cargo, npm, pip). Nothing prunes old keys: a worker keeps them until its workdir is wiped.
- `@task(secrets=["API_KEY"])` names secrets of the boss's (see Secrets) the task gets; a stage's `secrets = [...]` adds to each of its tasks'. Names are `[A-Za-z_][A-Za-z0-9_]*`. A `parallel` stage's tasks get theirs too, each a file of its own.
- `reboot()` cleanly reboots the task's VM and returns once it has booted again.
- `artifact(path, name="app.deb")` publishes a file or a directory as `name` (required, unique within the task). Like `run()`, `path` is inside the task's sandbox (`docker cp` / `scp -r` out), or on the worker when there is none. The boss keeps it once the task ends (pass or fail), lists it on the task page with a link to it in the artifacts' origin, and gives a file to tasks that ask for it. A directory travels from the worker as a tar stream (`GET /output/...` answers `application/x-tar`), which the boss unpacks with `tar` into a partial directory beside it, keeps only its files and directories (a link could lead anywhere on the boss, a pipe would hang its reader), opens them to intern 2 (0777/0666), then renames into place.
- `playwright(report)` keeps Playwright's HTML report, the directory its html reporter wrote, among the task's files as `playwright-report`, a name `artifact()` refuses: no artifact, so not listed, downloaded or fetched with `get_artifact`, but served with the artifacts on their port and deleted with them. It reads the report's own data (a zip in its `index.html`, as a data url) for its first failed test, or its first test when none failed, and that test's trace (its last try's), by its path in the report (`data/<sha>.zip`, or '' for none), goes to the boss as a `playwright` event, into the `playwright_traces` table. The task's page then shows Playwright's trace viewer, which the report carries, from the artifacts' origin (`trace/index.html?trace=…`), at that trace, with the log under it and no artifacts; a test with no trace shows the report. The boss puts `core/scripts/trace.js` first in the viewer's page. It lays the viewer out as tall as what it shows, so no pane scrolls: the actions down the left, a line each, beside the snapshot and the details under it, the snapshot's pane its scaled height at the pane's width (without the fake browser window the viewer draws around it), the bars without their padding; and it posts the page that height on every change, so the frame grows and shrinks with the tab shown (1067px for a 28-action test at 1400px wide, 1715px before), which the page takes only from the artifacts' origin. A snapshot's own document does not scroll either, so the wheel over it scrolls the page. And the viewer never scrolls the page: `scrollIntoView` does nothing, `focus` does not scroll, the keys that scroll (End, PageDown, …, in the viewer and its snapshots) do nothing but what the viewer does with them (dragging the timeline scrolled the page, and End in the actions), and Tab moves focus without bringing it into view, past the last stop leaving the frame the browser's way. So clicking a Playwright task, its cell in the grid or its row in the run's results, opens its failed test's trace, no page between. A Playwright test belongs to its task, never to the run, which has other tasks. `pipedefs/playwright.py` is a whole pipeline.
- `tests(total=1520, failed=0)` says how many tests the task ran and how many failed (the pipedef parses its test runner's output for them). The boss records them on the task, and the run's results add them up. `failures=["select1-1.4"]` names the tests that failed, as the log names them (the first ten are kept): the task page marks the first line naming each and opens its log at the first of those, rather than at the end, where a runner's summary only names them.
- Two ways to fetch one. Both return a `pathlib.Path` to the artifact on the worker (the file, not its contents: `copy()` it into the sandbox, or open it), GET it from the boss into the task's `inputs/` on the first call, and raise `LookupError` with the boss's reason when there is none.
  - `get_artifact_this_run(Build.packages, name="app.deb")`: this run. The task is a function of this pipedef, so the IDE checks it. The order of the stages alone decides what exists ("Can't get artifact note.txt of MadeLater.note because MadeLater.note hasn't run yet. Move MadeLater.note to a stage that runs before this one…").
  - `get_artifact(pipeline="app", stage="Build", task="packages", name="app.deb", run=LATEST)`: any run of any pipeline, this one included, all named by strings because an earlier run may have had other tasks. `run=LATEST` is the newest run in which the task passed and published it; `run="6dfde7"` (or more of the id, or all of it) pins one, ambiguous prefixes are refused. Logs `got app.deb of app Build.packages from run 6dfde7`.
- The task body is arbitrary Python running on the worker: subprocess, files, network, hardware.
- `@view(wide=False)` on a top-level function makes it a chart on the run's results page. It gets the run (`GET /api/run/{run}` as a dict) and returns a Plotly figure: a dict of `data` and `layout`, which needs nothing installed, or a `plotly` Figure where the boss has plotly, or `None` to show nothing, as a chart with no points shows (empty axes above the tasks). `log(Unit.test)` returns a task's log, `embed(E2e.browser, name="report.html")` shows an HTML artifact of the run instead of a chart (sandboxed: its scripts run, in an origin of its own). The boss runs views when the results page asks (`GET /api/run/{run}/views`), on the boss, with the pipedef as the run's commit has it; one that raises shows its traceback in its place. `wide` spans the row. The browser loads plotly.js only then, from `assets/`.
- **Parse is not AST.** The binary embeds `pylib` and `core/scripts/glue.py`. Glue execs the library into `sys.modules["bettertest"]`, execs the pipedef (compiled as `pipedef.py` so tracebacks point at it), then either dumps the structure as JSON, calls one task, or draws the views. Pipedefs `from bettertest import ...` only works because glue planted the module first. Glue reads JSON values on stdin, each on a line of its own: the library's source, the pipedef's, then `{run}` to parse or draw views, or, to start tasks, one `{target, files, task}` per task (see Worker output); `run` is what views get, and a view's `log()` asks for a log by printing `{"log": task}`, answered on stdin; `target` tells `run()` where to send commands, `files` where artifacts go and which boss, pipeline and run to fetch them from.

### Sandboxes

Sandboxes are decoupled from tasks so one can be shared by several tasks, or (later) started early to be warm. The boss calls `start-container` / `start-vm`, then `start-task` with `target` for each task that uses it, then `DELETE`. A sandbox that fails to stop fails its (last) task: a leak is not a pass.

- **Containers:** `docker run --detach --init --label bettertest.worker --name <uuid>`, its main process a shell loop reading a FIFO, `/var/tmp/bettertest/containers/<uuid>/commands`, bind-mounted at `/.bettertest`. `run()` makes a directory beside it holding the command and FIFOs for its stdout, stderr and exit code, and writes the directory's name into `commands`; the loop runs the command in the background, so a parallel stage's commands run at the same time. That skips `docker exec`, about 60 ms a command. Each command runs under a second tini (the `--init` one, `/sbin/docker-init`), in a process group of its own, its stdin one more FIFO, `alive`, that `run()` holds open while it runs. The label lets a restarted worker find leftovers. Deleting a container deletes the anonymous volumes its image declares (`docker rm --volumes`) and its channel directory.
- **A hung command dies with its task**, in a container or a VM alike. `run()` wraps each command in a watch that reads the shell's stdin, which only the task holds: the `alive` FIFO in a container, ssh's stdin in a VM (sshd gives each command a process group). Once the task dies (it timed out, or its caller hung up, which killed it and its ssh), stdin ends before the command does and the watch kills the group, so a hung command and what it started do not hold a CPU until the sandbox goes. A command that ends stops the watch, so processes it left running on purpose (`server > log 2>&1 &`) stay for the next `run()`.
- **Images the worker fetches:** `image` is a docker image name (`debian:trixie`); the worker pulls it. A URL instead is a `docker save` tarball, streamed into `docker load` once and tagged `bettertest-artifact:<hash of url>`. `vm` is the qcow2's own URL; the worker downloads it once into `vm-images/`. The pipedef names that source and never the boss. There is no registry of our own: docker's `insecure-registries` needs root on every worker, and a cache, when there is one, is the worker's.
- **VMs, rootless:** the binary's own `qemu-system-x86_64` or `qemu-system-aarch64 -M virt,gic-version=max,highmem=off -bios edk2-aarch64-code.fd` (arm boots through UEFI firmware, carried beside qemu like x86's SeaBIOS and found with `-L`; `highmem=off` because an M1's kvm maps only 36 bits), with `-accel kvm -accel tcg` (kvm when the user may use `/dev/kvm` and the vm is the worker's own architecture, emulation otherwise) with user-mode networking: the worker reaches the VM's sshd via a port forwarded on 127.0.0.1; the VM reaches the worker at 10.0.2.2. cloud-init (NoCloud via SMBIOS serial) fetches user-data from the worker and installs `bettertest-ready.service`, which POSTs to `/vm/{id}/ready` at the end of every boot, after sshd is up. So nothing polls or retries ssh, on the first boot or after `reboot()` (`POST /vm/{id}/reboot` runs `sudo systemctl reboot --no-block` over ssh, so the command returns once the reboot is queued rather than dying with the shutdown, and waits for that call: only it says the vm rebooted, since a fast shutdown, Fedora's often, still ends the ssh session before its exit status, and ssh exits 255; what ssh said goes into the error of a vm that never comes back). A copy-on-write overlay sits on a cached base image (`/var/tmp/bettertest/vm-images/<hash>.qcow2`). Per-VM ed25519 key, user `bt` with passwordless sudo. Each VM gets 2048 MiB and a virtio rng. A native vm has 300s to finish booting. An emulated one has 30 minutes: TCG keeps guest time on the wall clock, and Debian cloud's `/boot/efi` is required by `local-fs.target`, whose failure is emergency mode (sulogin, and the image locks root, so the boot never continues). The worker writes `systemd.default_device_timeout_sec=900 systemd.default_timeout_start_sec=900` into the image's grub.cfg once, with the binary's debugfs, before the first overlay: it removes the old name and writes a new file, then `e2fsck -fn` has to pass. debugfs `ln` does not keep a link count, so a name left on a deleted inode still reads back and the guest's journal takes that inode; the next boot stops at the GRUB prompt. Failures include the qemu log and console tail, with AppArmor's per-profile lines left out so the failing unit stays visible.

### Artifacts' origin

What a task made must never act as whoever looks at it, yet Playwright's trace viewer, which a report carries, runs only with a service worker, which a sandboxed (opaque) origin cannot register. So the boss serves artifacts on a second port, `--artifact-port` (7359), over HTTPS too when the boss speaks it, with the same certificate: an origin of their own. There `GET /{task}/{name}` is a file artifact, `/{task}/{name}/{path}` a file in a directory artifact (a directory's own path redirects to its slash, which is its `index.html`, so relative links resolve), each with its type from its name; `..`, `.` and empty parts are refused, and unpacking kept no links. It takes the same roles as the boss: the browser sends it the session cookie (cookies know hosts, not ports), so reading needs `read`. A page there can read nothing of the boss's origin, and the boss takes no change from it: every request that is not GET or HEAD and whose `Sec-Fetch-Site` is `same-site` (the artifacts' origin is the boss's site) or `cross-site` is refused (403), before any role is checked. curl and forges send no `Sec-Fetch-Site`, and the boss's own pages send `same-origin`. Artifacts of different tasks share the origin, so one task's page can read another's artifacts, which any task can fetch anyway; a service worker's scope stays within its task's path. The task page's frame is sandboxed with `allow-scripts allow-same-origin allow-downloads`, safe because its origin is not the page's, and without top navigation. A browser runs service workers only in a secure context, so the trace viewer needs the boss over HTTPS, or a browser on the boss's machine (`localhost`); elsewhere the viewer says so in its frame.

### Live updates: snapshot, then events, never a gap

State lives in the db as state (runs / stages / tasks / log lines), not as an event history to replay. Every SSE stream starts with a snapshot of current state, then carries events, both as one SSE message type (`Live<S>`) so the browser can never reorder them.

The boss writes to the db and broadcasts the event under one lock (`Boss::record`), and takes a snapshot and subscribes under that same lock (`Boss::subscribe`). So every event is either already in the snapshot or arrives afterwards — never both, never neither. A client that falls behind the broadcast buffer gets a fresh snapshot instead of a gap. With nothing else to say, a stream sends a `ping` event every 15 s (events for other pages are not something to say: a task page hears nothing of a busy pipeline's other tasks) (an event, not an SSE comment, because browsers keep comments from the page, and with a data line, because browsers drop an event without one). A stream is gzipped when the browser takes gzip, at gzip's default level (the fastest left a snapshot a fifth bigger), as one gzip stream per connection with a sync flush after every message, so nothing waits for the next message: a big snapshot shrinks about fourfold. The browser reconnects a dropped stream by itself; the page says the boss is lost only once it has heard nothing, not even a ping, for a minute, so restarts and wifi blips pass unremarked, and then opens the stream again itself: the browser waits forever on a connection that says nothing (half open after a network change, or never answered). Snapshots are bounded (`RECENT_RUNS` = 50 runs for a pipeline). The fold (`apply`) lives in `shared` and is what the frontend runs. A snapshot holds its runs behind `Arc`s and an event replaces only the run it changes, so the pipeline page re-renders only that run's row (`RunRow`, whose props compare by pointer, and its stages' `dense`): with 50 runs of 1520 tasks on screen, a live run costs one row per event, not the grid. A row's cells are HTML `run_row` builds, set as the row's innerHTML in one go: the page draws the header, measures the names, then adds the rows once, and a new tilt of the names draws no row again. In a dense stage, whose columns are narrower than a line so its tasks run together with no gaps, tasks alike side by side in a run are one cell across their columns, which names and opens the task under the pointer; every other stage has a cell per task, so a hovered or pressed cell lights up its task alone. So SQLite's 50 runs of 1,521 tasks, a failure or two each, are a few hundred cells rather than 76,000: showing that grid paints in 5 ms, not 100 (`pipeline_page.py` holds it to twice the time big_ish's grid takes, on the same machine). A snapshot is one query (`Db::runs`: the newest runs joined to their stages and tasks), and carries what the grid and results show: where a task ran is the task page's (`TaskSnapshot::worker`), and a run's task ids count up from one random id. Its runs travel in a short form of their own (`compact` in `shared`; the API and views keep `Run`'s JSON): each task a list rather than an object, its id the difference from the task before it (mostly 1) and each time the difference from the time before. The SQLite pipeline's page, 50 runs of 1521 tasks, is 3.8 MB of JSON and 0.94 MB on the wire, from 13.8 MB and 1.9 MB before the short form, and 17.2 MB and 3.6 MB before that (`boss::tests::the_sqlite_pipeline_s_page_loads_from_a_snapshot_of_what_it_shows` holds it under 4 MB and 1 MB). `boss::tests::a_big_pipeline_with_a_long_history_loads_at_once` holds the boss to 150 ms for a snapshot of 50 runs of 200 tasks, out of 300 (about 55 ms idle; time spent waiting for a CPU does not count, and what a loaded machine adds beyond that is why it is not 100), and `frontend/test/pipeline_page.py` the browser to 200 ms from a tab's click to every row of 50 runs of 50 tasks. Test builds are `opt-level = 1`, so those times mean what they will in a release. A stress test (20 concurrent runs, 60 clients joining at random) shows 0/60 diverging; a negative-control build with snapshot and subscribe 20 ms apart diverges 2/60.

### Repos

A pipeline that lives in a git repo is tied to commits. Every run records the commit and branch it tests (shown on the task page and as the run's tooltip in the grid), its pipedef is read from that commit, and each task runs in a fresh checkout of it.

- The boss keeps a bare mirror per repo in `/var/tmp/bettertest/repos/` (git `--shared=0666`, for intern 2), fetched at startup, when "new run" is pressed, and when a push arrives. Git gets the url without credentials, never in the mirror's config: it finds them through its `store` helper, in a 0600 file written for that one git command and removed after it (deliberately not 0666: it is a secret, and it outlives nothing). So with `--sources`, the token shows in no process's command line. A repo the forge cannot be reached for still serves from its mirror.
- Pipelines are the `.bettertest/*.py` files of the default branch (added to as fetches find more). The page shows the pipedef as the default branch has it; "new run" runs the default branch's newest commit.
- `POST /api/push-hook` takes a Forgejo/Gitea/GitHub push webhook: fetch, then start every pipeline the pushed commit has, at that commit. Tags and deleted branches are ignored, and a body with no `ref` (GitHub's ping, the first delivery of a new webhook) is answered 200 and starts nothing.
- A tab's stream holds the pipelines, and each pipedef, as its snapshot had them. A fetch that finds a new pipeline, or a pipedef the page shows changed, broadcasts `PipelinesChanged`, and every tab's stream ends on it: the browser opens it again, to a snapshot of the pipelines as they are now.
- Each run reports its state to the forge as a commit status, context `bettertest/<pipeline>`: pending when it starts, success or failure when it ends, linking to the pipeline page as the webhook or browser reached the boss. Forgejo and Gitea take that at `/api/v1/repos/<owner>/<repo>/statuses/<sha>` on the repo's host. A github.com repo is reported at `https://api.github.com/repos/<owner>/<repo>/statuses/<sha>`, with `User-Agent: bettertest` and the token from the repo url (`https://<token>@github.com/...` or `https://user:<token>@github.com/...`) as a bearer token. The token is not in that url, which is what a failure logs. GitHub answers 403, citing its user-agent rule, when the header is missing, and 401 when the header is present but there is no token. GitHub has no `warning` state and keeps 140 characters of description, so a cancelled run is `failure` there. A report the forge rejects is logged and the run still finishes. A pipedef that does not parse at the pushed commit is reported as failure.
- Only the newest commit of a branch is worth finishing. A run starting for a commit cancels the unfinished runs of the same pipeline on the same branch at other commits: the running task's stream ends with the reason ("cancelled: main @ 3fe66e3 replaced it"), so the worker kills the task while its sandbox is still stopped the normal way, and the stages left are skipped. The tasks it cut short show as cancelled, those it skipped as skipped; the run counts as failed, and the forge gets a `warning` status (GitHub records that as `failure`, since it has no warning).
- Anyone with `write` can cancel a running run the same way, with Cancel Run at the head of the run's results or in a task page's header (`POST /api/cancel-run/{run}`): running tasks are hung up on, and so killed, every task still to come is skipped without starting (a slot the cancel frees starts nothing more), and a sandbox still starting stops being waited for (the worker finishes starting it, and it is stopped as soon as it is up).
- The forge's branch protection makes `bettertest/<pipeline>` a required check, so a PR cannot merge until its newest commit is green.
- Workers need neither git nor the repo's credentials: they get `git archive` of the commit from the boss.
- The python library is the boss's, whatever the commit: a pipedef at an old commit runs against today's API.

### Restarts

A finished run can be restarted whole, from a stage, or from one task (`POST /api/restart/{run}[/{stage}[/{task}]]`, buttons on the task page). A restart is a new run at the same commit, with the pipedef as that commit has it (a pipedef file is read as it is now). What comes before the restart point is carried over instead of run again. What comes after runs again, since it builds on what changed.
- Restarting stage S carries over every stage before S. Each of their tasks must have passed: a stage after a failed one never ran, so its task page offers only "restart run" (the API answers 409).
- Restarting task T of S also carries over T's siblings, with whatever result they had, unless S shares a sandbox (not `parallel`) or T runs in one of the pipeline's sandboxes. There each task builds on the one before, so the whole stage restarts.
- A restart from S that needs one of the pipeline's sandboxes (`Sandbox`) starts at the first stage that uses it instead: the sandbox lived only as long as the earlier run, so it is built up again from there.
- A carried-over task is a new task run with the old state, worker and times, plus `carried_from`, which points at the task run that really ran. Its page shows that task's log and artifacts and links to its run, and `get_artifact_this_run` follows the pointer. On the grid, carried cells are faded.

### Restarting the boss or a worker

A deploy restarts both (`systemctl restart bettertest-boss bettertest-worker`), and no run fails for it, running or waiting. A restart ends the tasks it cuts short; their run goes on (`resume`), keeping its id, from its first stage that has not passed, or from the first stage that uses a `Sandbox` the rest need, since that sandbox went with the restart (as for a restart from that stage). Those stages run again whole. Their tasks are pending again and lose their artifacts; their logs stay, with a line saying why ("the boss restarted: running this again"). A run that already had a failed task ends failed; one whose pipedef no longer has the stages and tasks it had cannot go on and fails. Either way the tasks the restart cut short fail, their logs saying why ("the boss restarted, and the run cannot go on: …"), so a failed run always shows where it failed.
- **The boss** goes on, at startup, with every run still `running` in the db. It does nothing on SIGTERM: dying hangs up on its tasks, which kills them, as any hang-up does. Every command ends the process with its tokio runtime still up (`block_on` in `main.rs`): torn down, tokio refuses what tasks still ask of it ("background task failed"), and in `unified`, whose boss outlives the worker's goodbye by a moment, a run going on read its pipedef that way and failed.
- **A worker** on SIGTERM says `stopping` on its `/events` streams and waits (3 s at most) for each boss to hang up. Each boss first marks it down, so nothing starts there again, then cancels the runs with a task or a sandbox on that worker, marked interrupted: once stopped, they go on rather than fail, waiting for the worker to come back. Only then does the worker end its tasks and exit, so no boss takes their end for a failure. It exits once every process it started is gone: each task's process group, then each of its own children (the pythons that fork tasks, its vms' qemu, as `/proc/self/task/*/children` lists them), waiting 3 s at most for each, since systemd would find one still running left over. A worker that crashes or is SIGKILLed says nothing, and its tasks fail as before: a task that crashes its worker must not run again forever. The worker's systemd unit has `KillMode=mixed`, so the SIGTERM reaches the worker alone, not its tasks before it.
- **Waiting for it to come back.** A worker that went away less than two minutes (`COMEBACK`) after it was last heard from may be restarting: tasks that need it, by url or by labels nobody else has, wait for it as for one still connecting, rather than fail at once. A boss that starts counts from the heartbeat the db has, so after a deploy the run waits for the worker however the two restarts interleave.

### Workers page

The boss keeps a connection to every worker it knows: each one a pipedef names by url (enrolled when its pipeline page loads or a run starts), each one added on the workers page, and, in `unified`, the worker in that process, kept in the `workers` table. A task that only names labels runs on any enrolled worker whose labels cover that set. The connection is the worker's `GET /events` stream: one `worker` event saying what it is (hostname, arch, version), then a `stats` event whenever its machine's numbers change (see Worker upkeep), and keep-alives every 15 s. While that stream lasts the worker is up. When it ends, or stays quiet for 45 s (a frozen or unplugged machine never says goodbye), the worker is down, and the boss tries again after 1 s, doubling up to 30 s. The boss also tracks which tasks run on each worker. The workers page (`/workers`) shows all of it live, through the browser tab's one snapshot-then-events stream, which carries the pipelines too (`Part::Workers`, `Event::Worker`, `Event::WorkerForgotten`). The worker state lives in memory, changed only under the db lock as well, so the snapshot is gapless. "forget" removes a worker; a pipedef that names it adds it back.

### Worker upkeep

Nobody maintains a worker by hand: it measures its machine and frees its own disk.

- **Stats.** Every minute, and around each sweep, the worker measures memory (`MemTotal` and `MemAvailable` of `/proc/meminfo`) and disk (`statvfs` of `/var/tmp/bettertest`, the filesystem that holds its files: on nearly every machine docker's data root is on it too, and it is the one a worker can name without asking docker or root) and says so on `/events` as a `stats` event (`WorkerStats`: totals and available, in bytes, where it is with sweeping (`SweepState`: idle, waiting, sweeping), and its last sweep: when, by its clock, and how much more disk was free after it). The boss keeps them on the worker (`Worker::stats`, cleared while it is down), and the workers page shows "3.8/8.0 GB" for each ("3.8 GB of 8.0 GB free" in its title), a `low` badge on a low disk, and "sweeping once its runs end", "sweeping" or "swept 2h 05m ago, 3.2 GB freed" under it.
- **Sweep.** Sweep on a worker's row (an admin's only: `POST /api/sweep-worker`, which a running task's token may not call) has the boss `POST {worker}/sweep`, which answers at once (202, or 409 while one is under way: one at a time) and sweeps in the background.
  - **Runs hold the workers they use.** A sweep must never fail a run in progress, and a run may need again, in a later stage, what an earlier one left on a worker: an image it built, which pruning removes. So for every run in progress the boss holds each worker it has used: a `GET {worker}/hold` stream, opened when the run first claims the worker (or, for a run that carried tasks over or was resumed, at its start, for each worker those ran on, `Db::run_workers`), kept until the run is over (`Running::holds`, dropped with it), and opened again if it drops. The sweep waits (`waiting`) until no hold has been open for `HOLD_GRACE`, a minute, so a hold that drops and comes back (a boss restarting, a network blip) keeps it waiting; a worker that has just started waits as long, for its bosses to hold it again. Meanwhile the worker runs the tasks of the runs that hold it, and every boss gives it no task of another run (`pick_worker`), so the wait ends once those runs do. Holds are per connection, so a worker that several bosses use waits for all their runs.
  - Then (`sweeping`) it takes every slot of the worker, once the tasks running end (dispatch's, which hold nothing), and starts none until it is over (start-task is 409, "this worker is sweeping", and the boss gives no task to a sweeping worker). Then `docker system prune --all --force` and `docker builder prune --all --force` (a docker that fails or is missing is logged, and the rest goes on), the `tasks/` directories of tasks no longer running (each goes when its task ends, unless removing it failed; the running ones are in `TASKS`, before their directory exists), and the stale temporaries of `vm-images/` and `tools/`. Caches that `cache()` keeps and the vm images stay: a sweep never removes what a task may count on finding. Then it measures again and says so.
- **By itself.** The worker sweeps when its disk is low (`WorkerStats::disk_low`: under 15% of it available, or under 20 GiB where 15% is more), checked every minute, at most once every 15 minutes (`COOLDOWN`), so a disk a sweep cannot free is not swept over and over. It logs that the disk was low and how much each sweep freed.

### Users

Every request acts as a user: the one whose session cookie it carries, or else **logged out** (users row 0, always there). Roles are `none` < `read` < `write` (start and restart runs, add workers) < `admin` (settings and users). A request's role is the higher of its user's and logged out's, so logging in never takes anything away. Logged out starts as admin: a boss nobody locked down works as it always did, and the first admin is made by whoever opens the users page. To lock down, add an admin who can log in, then lower logged out (to `none`, everything needs a login).

- `auth::needed` maps a request to the role it needs: pages, assets, login and logout need none (the API calls a page makes are checked on their own); reads need read, other methods write; users, and changing settings, admin. Not enough is 401 when logged out (with what to do) and 403 when logged in.
- Passwords are Argon2id through the RustCrypto `argon2` crate, with its defaults (OWASP's minimum: 19 MiB, 2 passes), kept as PHC strings; at least 8 characters, hashed and checked off the async threads (the crate compares in constant time). Login gives the same answer for an unknown name as for a wrong password.
- Sessions: 32 random bytes in an HttpOnly, SameSite=Lax cookie; the db keeps only their sha256. 30 days since last use, extended at most once a day. Every page the boss serves sends the cookie again for 30 days, so the browser keeps it as long as the boss keeps the session.
- `credentials` holds every way a user can log in, several per user (`kind`: password, certificate, passkey); the users page has a column per kind.
- The boss refuses (409) any change that would leave nobody able to administer it: logged out below admin and no admin with a credential (`auth::locks_out`), since undoing that would mean editing the db by hand.
- **Certificate login** (needs HTTPS). An admin clicks New Certificate on a user's row: the boss makes a P-256 key and a self-signed client certificate for that user (CN = the name, two years, `clientAuth`), packs them as PKCS#12 under a random password, and hands both over once, as a download and a line to copy. It keeps only the certificate's SHA-256 fingerprint, label and expiry, as a `certificate` credential; at most 5 per user (`MOST_CERTIFICATES`), numbered on so no two share a name. Over TLS the boss asks every browser for a client certificate without insisting and takes any (`tls::Peer`, from the connection), and a known fingerprint is that user on every request, no password. bettertest is still no CA: nothing chains to anything, the fingerprint is the identity. Revoke deletes the credential, and the certificate logs nobody in from then on.
- **Passkeys** (need HTTPS, or a browser at `localhost`: browsers offer WebAuthn nowhere else). Users add their own from Add Passkey in the header; an admin may add one for anyone from New Passkey on their row, with an authenticator at hand (a security key to hand over, say). Log In With Passkey on the login page asks for no name: the passkeys are discoverable, so the authenticator offers the ones it holds for this boss. Every check of the ceremonies (challenge, origin, host name, user presence and verification, signature, signature counter) is webauthn-rs's, Kanidm's WebAuthn library, on the OpenSSL compiled in; `passkey.rs` only builds it for the origin the request came to (its Host header, https when the boss speaks it) and turns user ids into user handles. The browser's JSON forms (`parseCreationOptionsFromJSON`, `toJSON`) carry the options and answers, so the frontend only passes JSON along. A ceremony's state lives in memory for five minutes under an id the browser sends back, and works once (at most 10 000 under way). Registration asks for no attestation: whoever may add the passkey is trusted, like a password set by an admin. The db keeps webauthn-rs's record of each passkey (its public key and counter) under its credential id; at most 5 per user (`MOST_PASSKEYS`), listed on the users page with Revoke, like certificates. A passkey logs in to a session cookie, like a password.
- **Tokens.** `Authorization: Bearer <token>` acts as someone without a cookie. A running task's token: the boss makes one per task, good while it runs (`BossTask`, in memory, hashed), and sends it in `start-task` as `boss_token`; the worker and the task's python send it when fetching the checkout and artifacts, and it counts as `read`, so a boss locked down to `none` still runs its pipelines, and no more than `read`, whatever logged out may do. An API token: an admin makes one for a user on the users page (`POST /api/new-token`), shown once, kept hashed in `api_tokens`; it acts as that user, for scripts and curl. `POST /api/revoke-tokens` removes a user's.
- **The forge is a user too.** Before lowering logged out below `write`, add a service account (say `forge`, role `write`), make it an API token, and put `Bearer <token>` in the webhook's Authorization Header field (Forgejo and Gitea have one). Its pushes then start runs like any other write; the push hook has no auth of its own.
- The frontend knows who it is before rendering a page: the boss writes it into the document (`Boot`), and logging in or out loads the page anew, so nothing the app holds was loaded for someone else (a users page kept from before a login said "it needs admin access" until a reload, the 12/13 verification); with role none it goes to `/login?next=<page>` first, and comes back there once logged in. Someone already logged in who opens the login page goes on the same way, to `next` or home, in the login page's place in history, so going back does not land on the form. The users page shows its form and table only to an admin, the one role the boss lists users for; anyone else sees why not, and logged out, Log In under it. Every header ends with a person icon: logged in, a menu with the name, Add Passkey and Log Out; logged out, a link to the login page.

### Secrets

Values tasks need and nobody should read: API keys, tokens. The boss keeps them in the `secrets` table (name, value, in plain text: the db is 0666 for intern 2, so whoever may read the machine's `/var/tmp` may read them; key files beside it would be the same). The Secrets page (`/secrets`, its lock icon in the header for anyone logged in, and for logged out while it is admin) lists their names and sets and removes them; no route, page or `Boot` carries a value back. Its API needs admin, logged out too while logged out is admin, on a boss nobody locked down: once locked down, logged out gets 401, a logged-in non-admin 403, a running task's token 403.

- A task gets only the secrets it declares, its stage's and its own (`Task::secrets`). When it starts, the boss looks them up (`TaskIo::secrets`): one it does not have fails the task, its log naming each missing ("the boss has no secret X, Y: add it on the Secrets page"). Dispatch has no boss, so a task with secrets fails there, saying so. Otherwise `start-task` carries them, name to value, as JSON in a `secrets` field.
- The worker writes them as YAML, `"NAME": "value"` a line, every key and value double-quoted, `"` and `\` escaped, and anything outside YAML's printable set, its line separators and the byte order mark as `\uXXXX`: any string reads back as it was, and each line is JSON too, for a sandbox without a YAML parser (`json.loads("{" + ",".join(lines) + "}")`). It writes nothing of them to disk: they go under `/dev/shm/bettertest-secrets` (tmpfs; 1733, so another user's worker can add to it but nobody can list it), and never into a log.
  - In a container: `/dev/shm/bettertest-secrets/<container>/` (0711) is mounted read-only at `/run/secrets` from the start; a task's file (`<task>.yaml`, by the task's id, 0444) is there while it runs, so the tasks of a `parallel` stage each find their own. Read-only for the container's root too.
  - In a vm: written over ssh as root into `/run/secrets/<task>.yaml` (0444, root's; `/run` is tmpfs), and removed alone.
  - With no sandbox: `/dev/shm/bettertest-secrets/<task>.yaml`, 0400.
- `BETTERTEST_SECRETS` names the file: `run()` exports it into each command of a sandbox, and the task's python sets it in its own environment when it has no sandbox (the one environment variable bettertest sets, for the tests' sake; bettertest reads none). Only a task that declares secrets gets either.
- The file goes once the task is over, before its `exit` event, so the next task in the same sandbox never loses its own to this one's going; a task that ends otherwise (its caller hung up, a timeout, a cancel) removes it as its stream drops. A worker that starts removes what its user left in `/dev/shm/bettertest-secrets`.
- The boss masks every value the task was given in its log, as `***`, where it records each line from the worker (`BossTask::log_line`), so the db, the page and the SSE streams never hold one. Lines come whole (the worker splits output into lines), so a value without a line break is always within one; one with several is masked whole and a line at a time (lines of 4 characters or more: a lone `}` is no secret). Empty values hide nothing.

### HTTPS

Off by default: the boss speaks plain HTTP, and nobody deploying it meets a certificate. `boss --cert boss.crt --key boss.key` turns it on. bettertest is not a certificate authority and makes no certificates: whoever turns HTTPS on brings a PEM certificate (intermediates after it) and its key, usually from the site's own CA, which the site's browsers and workers already trust. The key stays in the file it was given; bettertest never copies it.

- At start the boss checks the pair: it refuses to start, saying which, for a key that is not the certificate's, an expired certificate, or a file that is not PEM. It logs the names the certificate covers and when it expires.
- The boss port (`--boss-port`, 7357 unless told otherwise) then speaks HTTPS only (OpenSSL, the one already compiled in, through `tokio-openssl`, as in axum's `low-level-openssl` example); a plain `http://` request gets no answer. Each handshake runs on its own task with a 10 s limit, so a stalled client blocks nobody. It speaks HTTP/1.1 only, with no ALPN: over HTTP/2 (#15), iPhone Safari got the page but never started the app, while headless Chromium and Playwright WebKit on Linux did, so only an iPhone shows it; `tls::tests` fails if the boss negotiates a protocol. Sessions resume (tickets and OpenSSL's session cache; a resumed session keeps its client certificate). Every accepted socket, plain or TLS, boss or worker, is `TCP_NODELAY`: otherwise a reply written in pieces waits ~40 ms for the client's delayed ack, which on TLS hit the first reply of every connection. A fresh TLS 1.3 connection is two round trips before the request (TCP, then the handshake) and a third for the response; 0-RTT would drop one of those and would also replay a POST, so it stays off. The certificate file is sent as given: give it an ECDSA P-256 key, smaller than RSA, so the chain fits the initial window and adds no round trip. OCSP stapling is not offered: a certificate with no OCSP URL has nothing to staple, and a staple adds bytes to every handshake.
- Measure TLS latency against the ping RTT, from a machine with no egress proxy: behind one, TCP connect times only the hop to the proxy, and the handshake carries the proxy's path, so it is not the server's latency. An extra handshake flight seen that way is the path's, not something the binary's cipher choice can fix.
- The settings page says whether HTTPS is on, for which names, until when, and warns from 30 days before expiry. A new certificate takes a restart.
- Workers: the certificate names a host, but a worker only knows the address the boss called it from, and that name may have no DNS record. So `start-task` carries `boss_name`, and the worker and the task's Python connect to that address while checking the certificate against the name, with the machine's trust store as everywhere else. A worker whose machine does not trust the certificate fails the task with the TLS error.

### Persistence

- sqlite at `/var/tmp/bettertest/bettertest.db`, rusqlite bundled, WAL, `synchronous=NORMAL`, foreign keys on.
- **No migrations, until release.** `schema.sql` is the schema, as if the db had never been any other way. A new db gets it; a db that has `task_runs` is used as it is, except that the db of 0.2.0, which its packages keep through an upgrade, gets the `tests` and `tests_failed` columns it predates, a db older than the failed tests' names the `failures` column, any older db the `logs` and `playwright_traces` tables, and one that kept a report as an artifact `playwright-report` and a test in `playwright_tests` the report alone, when the boss opens it (`db::prepare`). Every change to it is a breaking one: change `schema.sql` in place, and delete the old db. No version tracking, no upgrade code, no compatibility with older dbs or older workers: none of that until Iv says bettertest is released and backward compatibility starts to matter.
- Tables: `pl_runs`, `stage_runs`, `task_runs`, `log_lines` (one row per event from the worker: the lines of one stream that came together, see Worker output, kept together as they are shown), `playwright_traces` (the trace a task's page opens in the Playwright report it kept with `playwright()`, which goes with its artifacts), `secrets` (see Secrets), `logs` (an ended task's lines, packed into one row as deflated JSON: a run of SQLite's tests logs a million lines, 142 MB as rows and 5 MB packed; packed under the db lock, so a log that huge holds up the boss's other writes for about a second). Order is insertion order (`rowid`).
- **Heartbeats.** The boss writes a worker's to the `heartbeats` table whenever its `/events` stream says anything (a keep-alive every 15 s). Once one is gone, the db says when it went.
- Runs a boss left `running` when it stopped go on when it starts again (see Restarting the boss or a worker).
- A worker that goes quiet is down since its last heartbeat, not since the boss gave up on it 45 s later. A running task's stream from its worker carries keep-alives too: a task whose worker says nothing for 45 s fails ("lost http://…: it has said nothing for 45s"), so a frozen or unplugged worker cannot hang a run.
- **Retention.** The settings page (`settings` table) says how many days after a task ends its artifacts and its log are kept; empty keeps them forever, the default. The boss sweeps at startup, every hour, and when the settings are saved: in batches of 100 tasks, each its own short transaction, so running tasks keep logging. It deletes artifact files before their rows, so a failed sweep is redone rather than leaving files nothing refers to. A task records when retention dealt with it (`log_deleted_at`, `artifacts_deleted_at`), so its page and `get_artifact` say retention deleted them rather than that they never existed. Time is a parameter of the db functions, so tests check "30 days later" instantly (see the tests in `db.rs`); for end-to-end evidence, move tasks' `ended_at` back in sqlite and save the settings.
- Everything else on disk lives under `/var/tmp/bettertest` too: `task-artifacts/<task>/` (published by tasks, listed in `task_artifacts`), `vm-images/` (worker cache), `vms/` (per-VM scratch), `repos/` (the boss's bare git mirrors), `tasks/<id>/` (a worker's checkout, inputs and outputs of one running task), `dl/` (the musl binaries `install.sh` serves: `bettertest-x86_64` and `bettertest-aarch64`, written by deploy, mode 0644, because strangers pipe them to a shell).

### Worker output

`start-task` unpacks the run's commit (when it carries one) into `tasks/<id>/src/` from the boss's `/api/run/<run>/source.tar`, hands the task to the worker's `python3 -u -c GLUE start` for that pipedef, which forks it into that directory, and streams stdout/stderr as SSE events `stdout` / `stderr`, each holding the lines of that stream that came within 20 ms (`LINES_WAIT`) of the first, up to a line of the other stream (sent at the end of those 20 ms too, so the log keeps their order), a `data:` field a line (an event a line, a run of SQLite's tests, 1.05 million lines, cost the boss 62 s of CPU and the worker with its pythons 70 s, 6.3% on top of the tests' own and taken from them on a full machine; batched, 38–44 s and 61–68 s, 5.0%). What `run()` relays of a command (its stdout and stderr, from the container's FIFOs or ssh) python gathers too, in one thread: once a line has gone on, what follows waits up to 20 ms (`GATHER`) to go with it, unless the other stream speaks, whose line then goes in its place, or the command ends; never while output pours out. SQLite's tester flushes every line, and a wakeup a line in python and the worker cost them 47 CPU-s a run; gathered, 21 s, and the boss 11 s rather than 13. After the lines come one `artifact` event (`<id>/<name>`) per file or directory the task published, one `tests` event if it called `tests()` (`{"total", "failed", "failures"}`), one `playwright` event (a test's id in the report) if it called `playwright()`, then `exit` with the code (-1 for a signal). When the form carries `pipeline` and `run`, the task gets them and the boss URL `http://<caller ip>:<boss-port>` to fetch artifacts from (`https://<boss_name>:<boss-port>`, reached at the caller's address, when the boss speaks HTTPS). `boss-port` is `--boss-port` (7357 unless told otherwise), sent in the form; the IP is still the peer address of the connection. The worker keeps `tasks/<id>/` until the caller hangs up, so the caller downloads each artifact (`GET /output/<id>/<name>`) as its event arrives; then the directory goes, so a worker keeps nothing of a task once it is over. Output is split on raw bytes, decoded lossily, and `\r` becomes a line break, because axum's SSE encoder panics on a carriage return. If the caller hangs up, the stream drops and the task is killed: each task's fork runs in a process group of its own, and the whole group gets SIGKILL (through `sh -c 'kill -KILL -<pgid>'`, since std cannot signal a group and kill(1) is not on every machine), so a subprocess it started dies with it; the worker frees the task's slot once the group is gone. The group goes as soon as the task exits, too, killed by the python it is a fork of before that python sends the exit code: a server the task left running would otherwise hold its stdout open, and the task would never end. Starting python and running a pipedef of 1520 tasks takes about 30 ms, longer than many tests, so the worker keeps a python per pipeline, for the pipedef of its last task, that has run the library and the pipedef once and forks each task from there: two pipelines taking turns on a worker keep theirs. A changed pipedef starts a new one, and the old one, its stdin closed rather than killed, still forks the tasks it was given, and exits once they have ended. One that died (the OOM killer, a pkill) is started again for the next task; the tasks it forked that still ran fail (-1), since only it could learn how they ended. One that has not started a task 60 s after it was asked to (a pipedef whose top level hangs, and so reads no requests) is killed, and fails that task; each pipeline waits on its own python only, so a full stdin holds up no other pipeline. The task's exit code comes on a connection to a unix socket in the task's directory, which its python opens before it forks the task and answers on once the task has ended (only a parent learns how its child ended, and a fork in between that waited for the task took a third of a task's CPU); the task connects twice more, its stdout and its stderr. What the pipedef's top level raised, every task raises. A task that returns ends with `os._exit`, not python's own exit, which frees every object the pipedef made and so copies each page the fork shares with its python: for the SQLite pipedef that was 20 of the 26 ms of CPU each task cost the worker. Python's shutdown is skipped, but not what a task can see of it: its threads (other than daemon ones) are waited for and its atexit handlers run. Only a file object it kept, in a global or of its own making, and never flushed loses what it holds. A task that raises still exits the usual way, traceback and all. A 1520-task stage of `run("true")` on 8 slots took 12.4 s with a python started per task, 6.3 s forked, 2.1 s with a fork in between that waited for each task, and 1.7 s now (65 → 33 → 11 → 9 ms a task a slot).

### Frontend

Yew struct components, one per page (`PipelinePage`, `TaskPage`, …, in `pages/`), Elm architecture, no function components or hooks. The shell (the wasm, its JS and the CSS) loads once. Links use the History API, so moving between pages does not fetch the shell again, only that page's data; back and forward restore the URL and the page. The pipeline, workers, settings and users pages are all up from the start, whichever page the tab opened on, hidden but the one shown (`App::pages`, `keep_all`) with `content-visibility: hidden`, which keeps their style and layout, so going to one, the first time or again, in any order, paints what it holds at once, without any request: one frame. The users page asks for the users only for an admin, the one role the boss lists them for; anyone else it tells why not from `Boot`, as the boss would. Measured at 80 ms from the boss, a first visit took ~110 ms (a round trip on "Loading…") and a repeat 3 ms; now both take 3 ms. The tab holds one stream, `/api/events?first=<pipeline>`, the workers and every pipeline, which the pipeline page follows for the workers page (`Part`) whatever page shows, so going between pages never opens it again or fetches a snapshot the tab holds; the settings come in the document (`Boot`), and users read theirs once, when the tab opens (again after each change it makes there): both change rarely, and mostly on those pages. The users stay out of the document: they grow with the users table (2,000 made an admin's document 27.8 KB gzipped), and the document has to fit the first burst. A stream paints each part of its snapshot before it reads the next (`painted`, a frame and a turn after it), so the page on screen draws its own data before any other page's work holds up the frame (the 12/13 cold-load regression: /workers decoded every pipeline before its first paint). Once a snapshot part has painted, the other four pages go up too: a task page, which holds its own stream as well, gets its own data first and theirs after. Loading them where a page asked for them on its first visit, or on a pointer's approach, left the first switch from a task page a round trip slow and the grid a snapshot behind (the 12/13 measurements). A browser opens six connections to the boss for all its tabs, and hidden pages holding a stream each left the next page opened on "Loading…" (the 12/8 QA), so a tab holds one, two on a task page, and a tab out of sight none until it is shown again (the 12/9 QA). A task page goes once left: there is one per task. A refresh still works, because the boss serves `index.html` for every page. A path with a slash after it (`/login/`, `/pipeline/app/?run=…`) is redirected (308) to the one without, query and all, whatever it names, with one slash in front so `//elsewhere/` stays on the boss. `/` is the first pipeline's page, served directly (a redirect would cost a round trip); the document names that pipeline (`Boot::first`), and the app moves the address bar to it. Hashed shell files are cached forever; `index.html` is not, because it is what names them. A tab left open across a deploy would run its old app against the new boss, whose messages it may not read: every live stream's snapshot names the boss's build (an SSE `id:`, a hash of `index.html`, which names every shell file and asset), as does `Boot`, and a page running another build loads anew, once. What the app holds of the API lives in memory only, so it goes with it. The first document is the chrome burst; Syeve rides after it. See First load.

- Every page's header is one row, with no wordmark: the mark, the page's path and buttons (from the left, at every width), then an icon (a link, with its name as title and label) for each page, Pipelines, Workers, Settings and Users, and the person icon last (a link to log in, or the button that opens the account menu). All five are one control, `icon()` in `view.rs` and `.icon` in the CSS: lit and pressed like a button. The mark and the icons never move from page to page. Pipelines goes back to the grid of the pipeline shown last. On a phone (640px or less) the mark goes, since Pipelines goes home too; a page's path and buttons take a line of their own below the icons, but New Run, a button alone, stays on the icons' line, at its left. New Worker, too wide for that at 320px, heads the workers page at every width instead, as Cancel Run heads a running run's results. A phone's table rows set their fields apart with whitespace. No text is broken mid-word: on a phone the users and results tables show each row as a block of labelled values. The workers table is the exception: every row one line at every width, what does not fit ending in an ellipsis, its whole text in the cell's title.
- Pipeline page: run grid (newest run on top, one column per task, grouped by stage; the header follows the current pipedef, so tasks a run predates show empty cells), "new run" button, spreadsheet-style pipeline tabs along the bottom (they wrap, at most a quarter of the screen). A tab paints from memory: the page loads every pipeline through `/api/events?first=<pipeline>` (one stream for all, since a browser opens at most six HTTP/1.1 connections to the boss, for all its tabs), whose first messages are the workers and the snapshot of the pipeline its URL names, so that one paints before the rest arrive, and keeps them live while the tab shows one of the pages it feeds. A live change shows at once; those in the second after it wait, and show together at its end, so a live run redraws the grid at most once a second: a run of SQLite's tests ends ten tasks a second, and a layout of 50 rows of 1520 cells each time kept the browser busy. A pipeline shown before keeps its grid, hidden behind the one on screen (`content-visibility: hidden`, as kept pages are), so its tab only shows it: drawing SQLite's 50 runs of 1,521 tasks again took 0.7 s a switch, keeping it costs the DOM of each grid shown (a window's resize drops all but the one on screen, to be measured again); one not shown yet shows its header, is measured, then gets its rows, before the browser paints anything: yew's `not_browser_env` feature has it finish its work at once, where by default it yields to the browser every 16 ms and painted between those steps. The page never scrolls sideways, at any width and however many stages, the grid included. The grid is a CSS grid: each stage is √(its tasks) wide (on a phone, one cell a stage, or one cell a run where the stages do not fit across, see UI), so a stage of two is wider than a stage of one but each of its tasks narrower. Tasks sit 2px apart, stages 10px (or a tenth of a column, if less). Stage names, and task names, lie flat when they all fit. Otherwise they all tilt by one angle, the flattest that leaves neighbours half a line clear of each other across (or upright, where a stage is too narrow for that) and none past the grid's right edge, which ends each of a phone's lines (`label_layout`), measured after every render, on resize and once the fonts load. A stage whose columns are narrower than a line runs its tasks together into one bar, hides their names, and names the task in each cell's tooltip instead. A failed cell is 10px wide or more, over its neighbours, so a failure among 1,500 tasks a pixel or less each still shows and takes the pointer; on a phone or a touch screen, which show no tooltips, a failed run names its failed tasks (`Stage.task`, in red) under its row. A stage narrower than a line hides its own name too, rather than lay it over its neighbours'. Running cells pulse. A cell lights up and presses like a button, the whole stretch of tasks alike it stands for, and names the task under the pointer in its tooltip and opens it; a skipped task's cell is no link and does neither. With no pointer, the keyboard's, a cell opens the first of its tasks. A finished cell's tooltip says how long it took. The run id at the start of a row links to that run's results (`/pipeline/{pipeline}?run={run}`), shown instead of the grid (they open at their top; going back finds the grid scrolled as it was left), under a header of the run's id (the tab names the pipeline) and the commit it tested, but no New Run, which would start a run the page does not show; Cancel Run while it runs, then, for a run that was cancelled, "run cancelled" (a badge with no red: a cancel cuts a task short, or leaves a failed run without a failed task, which a failure always has), how many of its tasks passed, how many failed (a test failed), errored (failed without a failed test: crashed, timed out, or never called `tests()`), are running, pending, cancelled (cut short by a cancel) or skipped, how many of the tests they ran failed (once any ran: "0 tests" says nothing of tasks that run none) and, once it is over, how long it took (from its first task starting to its last ending, carried-over tasks left out); under that the same of the newest older run that is over, its id linking its results, to compare with; the pipedef's views (those with something to show), then every task with its outcome, stage, how long it took and its tests, failures first and the slowest first within each outcome.
- Task page, with a Playwright trace (see `playwright()`): the trace viewer in a frame as tall as what shows of the page but for a glimpse of the log under it, never under 60% of the screen, and taller as the viewer asks, so only the page scrolls; the page's `main` holds both and scrolls, so on a phone the log is a scroll away. No artifacts show. The page opens at the trace, not at the log's first failed test, which is still marked.
- Task page: path (`pipeline / run / stage / task`) plus its state unless it passed (a badge only for a failure: a task running, like one pending or passed, is plain text, the time counting up showing it under way, as the pulsing cell does on the grid; every element is there for state, hierarchy or the next action), the worker it ran on, how long it took (counting up while it runs, from the boss's clock in the snapshot), the commit, Cancel Run while the run runs and, once it is over, restart buttons under a Restart label (Task, Stage, Run; Task is primary when the task failed), then the live log. The log container is `flex-direction: column-reverse` so the browser keeps the newest line in view while the reader is at the bottom. A task that named its failed tests (`tests(failures=...)`) has the first line naming each marked, and its log opens with the first of them at the top, once, whether they are in the snapshot or come while the page watches. Each block of the log has a key, its place, so a block that comes is added after the others: unkeyed, yew moved every block's text along, and a reader scrolled up went back to the end.
- Settings page: artifact and log retention in days, with what saving deleted.
- Workers page: one row per worker, one line each (see above): the worker (the hostname it gives, or its url while it is down or has not said; red edge when down, with why), its IP (the host of its url, where the boss reaches it), arch, labels, version, how many tasks it runs of how many it takes, its memory and disk free (see Worker upkeep; how its sweep goes short on the row, whole in the title), up or down for how long, and the tasks running on it, then Sweep (a broom, for an admin) and Forget (a bin). Each column but uptime is headed by an icon, named in its title and label. On a phone (640px or less) arch, labels, version, busy, memory and uptime stand at no width, to leave the rest room. New Worker, above them, asks for a url. Every page header links to it.
- Icons come from OpenBridge (`@oicl/openbridge-webcomponents`), their paths inline and filled in the text's color; one it lacks is drawn in its manner (24px, filled, 2px edges) and says so in `view.rs`. The bettertest brand comes first: OpenBridge is a steer.
- Dark by default, light under `prefers-color-scheme: light`.
- Archivo is narrower than the system font it replaced, so UI text is sized for the old width rather than the guide's point sizes (copy 18px, grid labels 20px at width 62). Stage names keep their case. Buttons and links are in Title Case ("New Run").
- Looks follow `brand/style_guide.pdf`. Black ground, white type. Neutrals and one accent, red: primary buttons and the current tab. Links are the text's color, underlined, so a red one never reads as a failure. Pass green, fail red and running orange are the product's own colors, for state only. No gradients but the mark, no eyebrows, no monospace outside code, logs, ids, hosts, urls and figures. Fonts are Archivo (variable, moved along its width axis: 62 for labels and the grid, 80 for copy) and Martian Mono for code and logs, both self-hosted from `frontend/assets/` because the UI must work airgapped, cut to the widths (62% to 80%) and weights (Martian Mono 400 to 500) the UI draws in, and to the glyphs the features a browser applies by itself reach (`frontend/fonts.py`): 57 KB from 71 KB. Buttons and pop-up windows cut their top-left and bottom-right corners at 45° (10px, 6px small, 16px windows). The grid and logs stay square. Assets in `frontend/assets/` are served as immutable without a content hash, so a changed one needs a new `.vN` name.
- One override of the guide, by Iv: the gradient mark goes on white at any size, not only from 48px up.

### First load

The first ~14KB on the wire paints the chrome. The same first visit loads Syeve, the AI, so the whole visit will not fit in that budget. Both stand. Tracked by [#6](https://github.com/ivhacks/bettertest/issues/6) (the frame) and [#7](https://github.com/ivhacks/bettertest/issues/7) (Syeve in the background). This section is the guide for that work.

The standard is Nathaniel, [Why your website should be under 14kB in size](https://endtimes.dev/why-your-website-should-be-under-14kb-in-size/). A new TCP connection sends about 10 packets first, 10 × 1460 = 14600 bytes of payload after headers, then waits for an ACK. Fitting the compressed first response, headers included, in that burst saves a round trip. 14KB compressed is roughly 50KB uncompressed. When the page cannot fit, the first 14KB still has to render something useful. Some servers start with a larger window, and HTTP/3 still recommends a similar first burst. Treat 14KB as that rule of thumb.

What the burst is for is the HTML document, whichever page the URL names. It paints that route before the wasm: the same header the app draws (the mark, the route's own control, the page icons, the account), and "Loading…" in the page (the login page's form is the real one: it shows no data), in the real colors for the color scheme (`color-scheme` and the black or white ground in the document, so a dark visit does not flash white). A wordmark by itself is not a frame. A small script reads the path (and, on `/`, the first pipeline the boss wrote into the document) and fills that in before the first paint. When the wasm starts it sets `data-started`, drops the frame and draws in the same turn, so the header does not jump. The same inline script still stands watch: if the app has not started after 20 s, or a script error or unhandled rejection comes first, it writes "bettertest could not start: <why>" on the page and POSTs the same to `/api/startup-error`, which the boss prints to its log with the browser's User-Agent, since a phone's console is out of reach. Every page is that document with what the app starts from written into it before the frame's header (`Boot`: the build, who the browser is, the first pipeline, the certificate over HTTPS, the settings), so the app asks for none of it before it draws; the boss gzips it when the browser takes gzip, and sends `Cache-Control: private, no-cache`, because the document is what names the hashed shell, and says who the browser is. Someone who may read nothing (role none) gets no pipeline, certificate or settings in it, as the API would tell them none. Trunk minifies it, and the JS and CSS, in release builds. The JS the app calls (passkeys, plotly) is defined in the document rather than in a wasm-bindgen snippet, a file of its own; the mark is drawn by the stylesheet. Keep that document inside the burst. Leave the wasm, the fonts, and Syeve out of it. Browsers open six HTTP/1.1 connections to a host (the boss speaks no HTTP/2), and the document names everything the grid waits on, so all of it fits in them at once: the CSS, the JS, the wasm, both fonts (preloaded, so no page's first visit waits on one, its text invisible meanwhile), and the tab's stream. A seventh would queue for a connection and cost the grid a round trip. `shell.py` holds a cold load, every response a long round trip away, to three before the grid: document, shell, snapshot.

Syeve loads on that first visit no matter which page it is. It starts in the background once the frame is visible, so the chrome is already up, and it stays part of that visit. A 14KB total is impossible on a first load, and shrinking the visit by skipping Syeve is the wrong fix. Syeve is not in the app yet; #6 and #7 are the work.

After the first visit the shell stays. Hashed JS, wasm, and CSS, and the versioned files under `assets/`, are `public, max-age=31536000, immutable`. The app has no wasm-bindgen snippets (`inline_js`): their name follows the crate's name and version, not their code, so they cannot be cached forever, and an iPhone that kept an `inline0.js` from an earlier build never started the app ("Importing binding name 'passkey' is not found"). An in-app link pushes history and swaps the page component; the request is that page's live stream. Back and forward restore the URL and the page. A reload rechecks `index.html` and takes the shell from cache.

`frontend/test/shell.py` (cargo: `shell_nav::shell_stays_across_navigation`) measures this. The 14KB assertion is the document's `transferSize`, headers included. The same run downloads a Syeve payload larger than the burst and requires the document check to stay on the document. It fails when an in-app navigation transfers the shell or any other large body, when a repeat load transfers a large cached asset again, or when the document itself exceeds the burst. It also holds the wasm and checks the frame: painted, not the wordmark alone, the header within a few pixels of the mounted app, no sideways scroll at 320 and 390, in Chromium and in WebKit as an iPhone.

## Secrets

How a pipeline uses API keys and tokens. How the boss and worker keep them is under Architecture > Secrets.

- **Add one:** open the Secrets page (the lock icon in the header, \`/secrets\`), and enter a name and a value (logged in as an admin, or logged out while logged out is admin). Entering an existing name replaces its value. The page lists names only, and no page or route ever reads a value back. API (admin, logged out too while logged out is admin; once locked down, logged out gets 401, a non-admin 403): \`GET /api/secrets\` (names), \`POST /api/set-secret {"name", "value"}\`, \`POST /api/remove-secret {"name"}\`. Names match \`[A-Za-z_][A-Za-z0-9_]*\`.
- **Declare them:** a task gets only the secrets it names, plus its stage's:

  \`\`\`python
  class Test(Stage):
      labels = (Label.x86,)
      secrets = ["SHARED_TOKEN"]          # every task of this stage gets it

      @task(image="python:3.13", secrets=["SOUNDCLOUD_CLIENT_ID", "SOUNDCLOUD_CLIENT_SECRET"])
      def soundscrape():
          run("pytest tests/soundscrape")
  \`\`\`
- **Read them:** the file is \`/run/secrets/<task id>.yaml\` in a container or vm (a file per task, so tasks sharing a sandbox at once each read their own), or a 0400 file under \`/dev/shm/bettertest-secrets/\` for a task without a sandbox. \`$BETTERTEST_SECRETS\` always holds its path, both in the task body and in each \`run()\` command. It is read-only. Each line is \`"NAME": "value"\`, fully quoted and escaped, so the file is valid YAML and each line is valid JSON. Standard library only:

  \`\`\`python
  import json, os

  with open(os.environ["BETTERTEST_SECRETS"]) as f:
      secrets = json.loads("{" + ",".join(line for line in f.read().splitlines() if line) + "}")
  client_id = secrets["SOUNDCLOUD_CLIENT_ID"]
  \`\`\`
  (\`yaml.safe_load(f)\` also works where PyYAML is installed.) Only a task that declares secrets gets the file or the variable, and the file is gone once the task ends.
- **A missing secret:** a declared name the boss doesn't have fails the task before it runs, and its log says \`the boss has no secret X, Y: add it on the Secrets page\`.
- **Limits:**
  - \`bettertest dispatch\` has no boss, so a task with secrets fails there.
  - The boss replaces each value in the task's log with \`***\`. That masking is a backstop, not permission: never print, echo or log a value, an encoding of one, or the file.
  - Values are stored in plain text in the boss's db (see Known gaps).

## HTTP API

API names are verb-noun where a bare noun is ambiguous: `POST /api/run` could mean start or get, so it is `POST /api/start-run/{pipeline}`. Unambiguous reads stay nouns.

```
Boss :7357 (`--boss-port`)
  /, /pipeline/{pipeline}, /task/{task}   pages, each the document with `Boot` in it (/ is the first pipeline's)
  /pipeline/{pipeline}?run={run}          a run's results instead of the grid
  /workers, /settings, /users, /secrets, /login  pages
  GET  /api/pipelines                     pipeline names
  GET  /api/events?first={pipeline}       SSE: a browser tab's one stream: the workers, then every pipeline's
                                          snapshot (pipedef + newest runs, in short form), first's first,
                                          each a message, then the events of the workers and of all their
                                          runs
  POST /api/start-run/{pipeline}          create a run, returns it (422 if the pipedef is broken)
  POST /api/push-hook                     Forgejo/Gitea push webhook: runs every pipeline at the commit
  POST /api/cancel-run/{run}               cancels a running run, all of it (409 once it is over)
  POST /api/restart/{run}[/{stage}[/{task}]]  restart from there, carrying over what came before; returns the
                                          new run (409 while the run runs, or if an earlier stage failed)
  PUT  /api/settings                      {"artifact_days": 30, "log_days": null}, null keeping forever;
                                          applies them at once, returns {"logs": n, "artifacts": n}
                                          that it deleted
  POST /api/startup-error                 plain text: why this browser could not start the app; the boss logs it
  POST /api/login                         {"name", "password"}: sets the session cookie
  POST /api/logout                        ends the session
  GET  /api/users                         every user, logged out first, with counts of each kind of credential
  POST /api/add-user                      {"name", "role", "password"}
  POST /api/new-token                     {"id"}: a new API token for the user, returned this once
  POST /api/new-certificate               {"id"}: a client certificate for the user: {"label", "p12" (base64),
                                          "password"}, this once; 409 over plain HTTP or past 5
  POST /api/revoke-credential             {"id"} of a certificate or passkey credential
  POST /api/new-passkey-options           {"id"} or {"id": null} for oneself: {"ceremony", "publicKey"}, WebAuthn creation options;
                                          an admin's for others; 409 past 5
  POST /api/new-passkey                   {"ceremony", "credential"}: what navigator.credentials.create() made, as toJSON() gives it
  POST /api/passkey-login-options         {"ceremony", "publicKey"}: WebAuthn request options, for anyone
  POST /api/passkey-login                 {"ceremony", "credential"}: what navigator.credentials.get() signed; sets the session cookie
  POST /api/revoke-tokens                 {"id"}: removes all of the user's API tokens
  GET  /api/secrets                       the secrets' names, never their values (an admin)
  POST /api/set-secret                    {"name", "value"}: adds a secret, or gives it a new value
  POST /api/remove-secret                 {"name"}
  POST /api/set-role | set-password | remove-user   {"id", "role" | "password"}; 409 if it would lock everyone out
  GET  /api/workers                       the workers the boss knows, up or down, and what runs on them
  POST /api/add-worker                    {"url": "http://worker-host:7358"}
  POST /api/forget-worker                 {"url": ...}; a pipedef that names it adds it back
  POST /api/sweep-worker                  {"url": ...}: the worker sweeps (admin); 202, 409 while it already is
  GET  /api/run/{run}                     {run} is a uuid
  GET  /api/run/{run}/events              SSE
  GET  /api/run/{run}/source.tar          git archive of the commit the run tests
  GET  /api/run/{run}/views                the pipedef's views drawn for the run: [{name, wide, figure | page | error}]
  GET  /api/task/{task}/log               plain text (a carried-over task's is the log of the task that ran)
  GET  /api/task/{task}/events            SSE: snapshot (log and artifacts so far), then events
  GET  /api/run/{run}/artifact/{stage}/{task}/{name}   the same by name, for a later task of the run;
                                          404 says why there is none
  GET  /api/pipeline/{pipeline}/run/{run}/artifact/{stage}/{task}/{name}
                                          {run} is `latest` or a run id (prefix ok); header
                                          bettertest-run names the run; 404 says why there is none
  GET  /install.sh?arch=x86_64|aarch64    a shell script: download that binary, install it to ~/.local/bin,
                                          run unified on an example pipeline (helloworld, labeled for the arch)
  GET  /dl/bettertest-x86_64              that musl binary, from /var/tmp/bettertest/dl (aarch64 the same way);
                                          404 names the missing file. No role: the homepage's curl|sh is public

  boss → worker, per task (the worker learns the boss's address from these calls):
  POST {worker}/start-container | start-vm  (when the task has an image | vm)
  POST {worker}/start-task                  multipart: pipedef, stage, task, target, pipeline, run, commit,
                                            boss_token (the task's, to fetch from a locked-down boss)
                                            boss_name (the certificate's name, when the boss speaks HTTPS)
                                            boss_port (where the boss listens; the IP comes from the connection)
                                            secrets (JSON, name to value: those the task declared)
  GET  {worker}/output/{id}/{name}          each artifact the task published, before hanging up
  GET  {worker}/events                      for as long as the boss knows the worker
  GET  {worker}/hold                        for as long as a run in progress has used the worker
  DELETE {worker}/container/{id} | vm/{id}

Artifacts :7359 (`--artifact-port`), an origin of their own (see Artifacts' origin)
  GET  /{task}/{name}                     a file artifact, typed by its name
  GET  /{task}/{name}/{path}              a file of a directory artifact; `{name}` alone redirects to
                                          `{name}/`, which is its index.html

Worker :7358 (`--worker-port`)
  GET    /health
  GET    /events                          SSE: a `worker` event (hostname, arch, version, labels, capacity), then
                                          `stats` events (memory, disk, sweeping) as they change, and keep-alives
  POST   /sweep                           frees disk in the background (see Worker upkeep): 202, or 409 while it is
  GET    /hold                            a run in progress holds the worker while this lasts: no sweep starts
  POST   /start-container                 {"image": name or tarball URL} → {"id"}
  DELETE /container/{id}
  POST   /start-vm                        {"image": qcow2 URL} → {"id"}, once booted
  DELETE /vm/{id}
  POST   /start-task                      SSE: stdout / stderr lines (those 20 ms apart or less in one event),
                                          artifacts, then exit
  GET    /output/{id}/{name}              a file the running task published
  GET    /vm/{id}/{user-data,meta-data}   for cloud-init inside the vm
  POST   /vm/{id}/reboot                  reboot cleanly, return once booted again
  POST   /vm/{id}/ready                   the vm finished booting (from inside the vm)
```

## Deploying

### With root: the .deb or .rpm

```sh
sudo apt install ./bettertest_0.2.0_amd64.deb      # Debian, Ubuntu
sudo dnf install ./bettertest-0.2.0-1.x86_64.rpm   # Fedora, RHEL
```

Both packages do the same: each installs `/usr/bin/bettertest`, creates a `bettertest` system user (member of `docker` and `kvm`), and enables and starts `bettertest-boss` (port 7357 unless `--boss-port`, pipelines from `/etc/bettertest/pipedefs`, which ships `helloworld.py`) and `bettertest-worker` (port 7358 unless `--worker-port`). Both restart on failure and start on boot, and restarting them (to deploy a new binary) fails no run. A worker a pipedef names by url is enrolled when that pipeline is loaded. `helloworld.py` asks for the `x86` label instead, so enroll that worker once, on the workers page or with `POST /api/add-worker` and `{"url":"http://[::1]:7358"}` when it is on the same machine. Add a pipedef to `/etc/bettertest/pipedefs` and `systemctl restart bettertest-boss`. Depends only on `python3`, since the binary is static; recommends docker for containers; VMs need nothing installed. Data stays in `/var/tmp/bettertest`, even on purge. The packages declare the `docker` group themselves (`g docker -` in sysusers.d), so rpm sees it provided and installs without docker present.

### Without root (the word doc)

Both machines: copy `bettertest` from the flash drive anywhere in your home directory, `chmod +x bettertest`.

```sh
# worker machine (needs python3, docker for containers; vm tasks need only kvm, see Machines)
# its labels are its architecture (x86 or arm) plus any --label
nohup ./bettertest worker > worker.log 2>&1 &

# boss machine (needs python3 and git). A pipedef names a worker url, or labels.
# The pipelines here ask for labels, so enroll the worker once.
echo http://ci:TOKEN@forge-host:3000/team/app.git > sources.txt && chmod 600 sources.txt
nohup ./bettertest boss --sources sources.txt > boss.log 2>&1 &
# (or pipedef files: nohup ./bettertest boss app.py ...)
# enroll the worker once. Tasks run on any enrolled worker whose labels cover what they ask for.
curl -X POST http://boss-host:7357/api/add-worker \
  -H 'content-type: application/json' \
  -d '{"url":"http://worker-host:7358"}'
# then in the forge, repo settings > webhooks: push events, POST, json, to
#   http://boss-host:7357/api/push-hook
#   (once logins are needed: Authorization Header "Bearer <the forge user's API token>", see Users)

# The pipedef names the image. The worker pulls a docker name, or downloads a vm from
# the qcow2's own URL. Neither is an address of the boss.
#   @task(image="debian:trixie", labels=[Label.x86])
#   @task(vm="https://cloud.debian.org/images/cloud/trixie/latest/debian-13-genericcloud-amd64.qcow2", labels=[Label.x86])
```

Open `http://boss-host:7357`. History lives in `/var/tmp/bettertest` and survives reboot. Starting boss and worker again after a reboot is the machine's job (systemd, as the .deb and .rpm set up, or whatever else it uses), not bettertest's.

## Development

```sh
./build.sh                                   # trunk release build of the frontend, then cargo release
./deb.sh                                     # after build.sh: target/debian/bettertest_<version>_<arch>.deb
./rpm.sh                                     # after build.sh: target/rpm/bettertest-<version>-1.<arch>.rpm
./release.sh 0.2.0                           # both archs, every package, into dist/0.2.0/
./deploy.sh root@real-live.bettertest.dev    # after build.sh: back up the db, swap the binary in, restart
target/x86_64-unknown-linux-musl/release/bettertest unified pipedefs   # http://[::1]:7357
cd frontend && trunk serve                   # :8080, proxies /api/ to :7357, hot reload
cargo test                                   # after build.sh, which builds the frontend the tests serve: core + frontend (exact HTML; shell and pipeline page in Playwright); needs docker, and tools.sh's build needs
python3 frontend/test/narrow.py              # phone widths, against `unified frontend/test/long_names.py`
./prettify.sh                                # clippy --fix, fmt, one blank line between fns, ruff, ty
```

- **Tests need nothing from the machine but docker** (and the build tools below). Every image, the tests' and the pipelines', is built with `docker buildx build --load`, never plain `docker build`, which falls back to the deprecated legacy builder where the buildx plugin is missing (Ubuntu's `docker.io` ships it as `docker-buildx`). A test failure is never "environmental": one that only happens on a fresh machine is a bug to fix. A test that uses docker calls `require_docker()` first, so without it the test fails saying docker is missing. What else a test needs comes in an image or in the binary: the vm test runs the qemu-img, debugfs and e2fsck the binary carries (`tools.rs`), and makes its ext4 fixture with mkfs.ext4 in `bettertest-test-mkfs`; the frontend's shell test drives Chromium and WebKit in `bettertest-test-playwright`, built on Playwright's own image; docker's cache makes both instant after the first build. Cloud agent VMs run `.cursor/install.sh` (docker and buildx, rust, its targets, trunk, zig and what tools.sh builds with) once per environment build and `.cursor/start.sh` (dockerd, the socket open to the agent's user) on every boot; `.cursor/environment.json` is what tells them to.

- **Tests keep out of a real worker's files.** The test build's workdir is `/var/tmp/bettertest-test` (`workdir.rs`, `cfg!(test)`), so the suite can run on a machine that is also a worker without deleting its tools, images or tasks. A test names its scratch directories with `workdir::dir`, never a path under `/var/tmp/bettertest`; `tools.rs`'s tests check a real worker's tools survive a run.

- Core embeds `frontend/dist` at compile time, with brotli and gzip copies `core/build.rs` makes (brotli where the browser takes it, over HTTPS or at localhost; the wasm is 160 KB in brotli, 194 KB in gzip): build the frontend (`frontend/build.sh`, which `build.sh` runs) before `cargo run`, or the binary serves a stale UI. Nothing else builds it: the frontend's browser tests serve that same `dist/`, and fail, saying so, when it is missing or older than the source. The wasm goes through `wasm-opt -Oz` (trunk downloads binaryen the first time).
- `uv sync` at the repo root installs `pylib` editable so IDEs type-check pipedefs.
- The dev db is `/var/tmp/bettertest/bettertest.db`. After a change to `schema.sql`, move it aside (never delete someone's db without asking) and let the boss make a new one.
- Build machine needs: rust with the `<arch>-unknown-linux-musl` (`x86_64` or `aarch64`) and `wasm32-unknown-unknown` targets, trunk, `musl-gcc` (Fedora: `musl-gcc`), the Perl modules OpenSSL's build uses (Fedora: `perl-FindBin perl-IPC-Cmd perl-File-Compare perl-File-Copy perl-lib perl-Time-Piece`), `dpkg-deb` for `deb.sh` (Fedora: `dpkg`), and `rpmbuild` plus the systemd rpm macros for `rpm.sh` (Fedora: `rpm-build systemd-rpm-macros`). `tools.sh`, which cargo runs first (`core/build.rs`), so `cargo build` and `cargo test` on a fresh checkout get the tools too, also needs zig (a tarball from ziglang.org, on PATH), python3 with venv (Debian: `python3-venv`), ninja, pkg-config, make, perl, curl, bzip2 and zstd, but not binutils; it names any of them that is missing. It downloads pinned source tarballs (checked by sha256) of qemu, glib, pixman, libslirp, zlib, pcre2, libffi, e2fsprogs and OpenSSH, cross-compiles them static for musl with `zig cc`, and puts the results, zstd-compressed, in `target/tools/<arch>/`, which the binary embeds. A few minutes the first time; skipped while `target/tools/<arch>.stamp` matches the script.
- `build.sh` passes `--target $(uname -m)-unknown-linux-musl`, so it builds for the machine it runs on. Besides making the binary static, an explicit target keeps `-Crelocation-model=static` and `-Cforce-unwind-tables=no` off the proc-macro dylibs.
- Cross-building for another target, without root, uses zig as the C compiler: `RUSTFLAGS="-Crelocation-model=static -Cforce-unwind-tables=no" cargo zigbuild --release -p bettertest --target aarch64-unknown-linux-musl` on x86_64 (or `x86_64-unknown-linux-musl` on aarch64). Needs zig (a tarball from ziglang.org, unpacked anywhere on PATH), `cargo install cargo-zigbuild`, and `rustup target add <target>`.
- **bettertest tests itself** with `.bettertest/bettertest.py`, five stages, each a step: Prepare (the image the packages build in; artifacts made on the worker and in a container), Build (the .deb and .rpm, and the aarch64 binary cross-built with `./build.sh aarch64`, while a Debian 13, a Fedora 44 and an emulated aarch64 Debian 13 VM boot), Install (each package on its distro; copies to and from the arm VM, where the aarch64 binary parses a pipedef; every check of artifacts, and of the errors for ones that are not there; the intern test, see Machines), Reboot (every VM), Check (the services came back, the web UI is up, a helloworld run passes; the arm VM really rebooted; Chromium times the five pages with `frontend/test/speed.py`: each fully cold to first paint and to fully loaded, a pipeline tab switch, and navigating from the pipeline page to each other page and back with the back button, each the fastest of a few tries and failing over its limit; the results page charts each time as a bar, green within its limit and red over it, the limit named on hover). The timings take turns in one `PAGES` sandbox of `.bettertest/playwright.Dockerfile`, the image the frontend's browser tests use too, built in Prepare. The check enrolls the vm's own worker at `http://localhost:7358` before that helloworld run, because helloworld only asks for the `x86` label and a freshly installed boss knows no worker. The VMs are `Sandbox`es that live across those stages, three of them at once, and the intern's VM a fourth during Install, each 2048 MiB: about 8 GiB before qemu overhead and the package build running beside them, so the worker needs roughly 10 GiB of RAM and nested virtualization. A 4 GiB machine cannot run this pipeline. The worker runs with `--tasks 8`. Build starts five tasks at once, so `--tasks 5` does not queue there; fewer only queues, and the VMs still all stay up. The arm VM is emulated, by the binary's own qemu; boot gives up after 30 minutes. Run it with a copy of the binary, pointed at the repo through a sources file, so the token shows in no process list: `echo http://ci:TOKEN@forge-host:3000/team/bettertest.git > sources.txt && chmod 600 sources.txt && cp target/x86_64-unknown-linux-musl/release/bettertest /tmp/bt && /tmp/bt unified --sources sources.txt`. Unified enrolls its own worker, which has the `x86` label the pipedef asks for. It names the Debian 13 genericcloud (amd64 and arm64) and Fedora 44 Cloud Base Generic images at their upstream URLs, and the worker downloads those. Push (or start a run). The packages build in a fresh container of `.bettertest/build.Dockerfile` (the build machine above, on Fedora), which the Prepare stage builds on the worker first (docker's cache makes that instant, and keeps the vm tools `tools.sh` builds in it until the script changes), so runs at the same time share nothing; a build starts from nothing, about two minutes. It fails unless the binary is fully static (`readelf` finds no interpreter or dynamic section).
- **Binary size.** The static release binary is about 21.8 MB on stable, 11 MB of it the compressed vm tools (10.4 MB before them, 8.7 MB before HTTPS, users and webauthn-rs; 3.5 MB when it was dynamically linked). An experiment on nightly (`-Zbuild-std`, `-Cpanic=immediate-abort`, trimmed axum features; the code is gone) reached 362 KB. Biggest single win: `-Cforce-unwind-tables=no`. **Unsound here, never use:** `-Zvirtual-function-elimination` (segfaults at startup) and lld `--icf=all` (breaks async waker vtable identity). `opt-level = "z"` beats `"s"`.

### Releases

Semantic versioning, from `core/Cargo.toml`'s version; a release is the tag `v<version>` on master plus a GitHub release of that name with `release.sh`'s files attached. `./release.sh <version>` (on x86_64, zig on PATH) refuses a version Cargo.toml does not have, then builds each architecture once and packages it, so all of an architecture's files carry the same binary (rpm's post-install scripts are off so it does not re-strip it):

```
dist/0.2.0/  bettertest-0.2.0-x86_64-linux  bettertest-0.2.0-aarch64-linux
             bettertest_0.2.0_amd64.deb     bettertest_0.2.0_arm64.deb
             bettertest-0.2.0-1.x86_64.rpm  bettertest-0.2.0-1.aarch64.rpm   SHA256SUMS
```

To release: bump the version in `core/Cargo.toml` and the homepage's footer (`site/phone.py` fails until they agree) in a PR, merge it, tag the merge commit, run `release.sh`, and create the release on GitHub with the files.

### Verification toolkit

What has worked for evidence on this machine:

- curl against the API, `curl -N` for SSE streams, `sqlite3` on the db, `ls -la` for permissions.
- Playwright + Chromium (Python package installed) for driving the UI, asserting DOM state and taking screenshots in both color schemes.
- `sudo -n -u nobody ./bettertest boss ...` to play intern 2 against intern 1's files.
- `kill -9` of boss or worker mid-run for crash recovery; `dispatch` + kill for hang-up.
- The gapless stress test above, plus its negative control, whenever the live-update code changes.
- Keep evidence outside `/tmp`: a reboot wipes it.

## Coding style

- Simple, readable, minimal. Write for the next person reading the file. Anti-code-golf, anti-slop.
- One approach that always works. No try-this-then-fallback. No "just for now" second path.
- **Crashes are catastrophic.** Five years, no intern, no restart. Pick the API that **cannot panic**. A `Result` you `unwrap` is a crash you chose. No `unwrap` / `expect` / `panic!` / indexing that can go out of bounds outside tests. The release profile is `panic = "abort"`: a panic anywhere, even in a spawned task, kills the whole process.
- Smallest working thing, then iterate. No speculative abstractions until there is a second real use.
- **Signatures are minimal and sensible.** A function takes only what it needs and returns only what its callers use, in types that say what they mean; never shape a signature to save lines.
- **Execution order is the order in the file.** Stages run top to bottom, one at a time, exactly as written. Never add ordering schemes: no `after` / `inputs` lists, no graphs inferred from what a task reads or writes, nothing that runs a stage or a task anywhere other than its place in the file. A task's `needs` only decides whether it still runs once an earlier stage failed, never when. Concurrency comes only from tasks within one stage. Someone reading the pipedef top to bottom must know the order without thinking.
- Don't make simple fixes to complicated problems, or complicated fixes to simple ones.
- **Security code is a library's.** Cryptography and security protocols (TLS, password hashing, WebAuthn) go through a vetted library: OpenSSL, webauthn-rs. Never hand-roll their parsing or checks, even when it looks like a few lines; a dependency beats owning that code.
- Delete code whenever it can go without breaking anything.
- Comments say *why*, never *what*. No progress printouts in code ("🚀 downloading...").
- **Cargo.toml.** Pin minor versions only (`serde = "1"`, never `1.0.229`). Stay on the latest minor (`cargo update`). Never `default-features = false` — readable toml beats stripping features. Trim aggressively: no crate we do not need. Prefer deleting a dependency over adding one.
- Frontend HTML tests assert **exact** HTML strings, not `contains()`.
- **Tests live apart from the code**, in `core/test/` and `frontend/test/`, one file per module they test. Each is still that module's child, so it reaches what the module keeps private: the module ends with `#[cfg(test)] #[path = "../test/<module>.rs"] mod tests;`. Not `tests/`, which cargo would build as separate crates that see only public items.
- Validate by running the thing. Never claim something works without having run it.

## Git and PRs

- GitHub at https://github.com/ivhacks/bettertest is the source of truth (git remote `origin`), and where PRs go. Never fork.
- Master is the only long-lived branch. Feature branches are short and literal (`trim-noise`, not `gork/trim-noise`, not a joke) and are deleted after merging.
- Claude commits as **`clod`** (`clod@bettertest.dev`) and pushes, opens PRs, answers review comments and merges through GitHub's API with a token Iv gives per session, never stored in git config or files in the repo.
- PRs land on master as **squash merges**: one commit per PR. Merge once Iv approves, or, when Iv has handed over merging, once `cargo test --workspace` has 0 failures and the VE is on the PR.
- Commits by Claude end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`; PR descriptions end with `🤖 Generated with [Claude Code](https://claude.com/claude-code)`.

### Verification evidence

Every PR must have verification evidence (VE) in its comments: collected material proving the change was run and works as intended — logs, captured API requests and responses, screenshots. It must be complete enough that the reviewer would gain nothing by pulling the PR and running it. Capture real data; never invent it.

## Known gaps

- Of the supported targets, only x86_64 and aarch64 Linux build and run today. The worker leans on Linux (`/var/tmp`, `/proc`, `kill`, docker, qemu), so Windows and macOS need their own ways to run tasks and sandboxes, and macOS allows no fully static binary (libSystem is always dynamic). Cross-builds are only set up between the two Linux targets.

- Forgejo refuses webhooks to private addresses unless its `app.ini` says `[webhook] ALLOWED_HOST_LIST = private` (or the boss's host).
- While logged out may `write`, anyone who can reach the boss can make the push hook run a commit the repo really has. Lock down, and give the forge a service account's token (see Users).
- A repo url given on the command line to `boss` or `unified` shows its credentials in the process list. Both take `--sources` instead.
- The static binary resolves names through `/etc/hosts` and DNS only, not mDNS: `forge.local` fails ("dns error") where git and curl, which use glibc's resolver plugins, succeed. Use an IP or a DNS name.
- Commit statuses on GitHub need a token in the repo url (a classic PAT with `repo:status`, or a fine-grained token that can write commit statuses). The request sends `User-Agent: bettertest`; without that header GitHub answers 403. Without a token the report is 401 and the run still finishes. The token is not written into the logged url. GitHub has no `warning` state, so a cancelled run is reported as `failure`.
- `dispatch` has no run or boss, so its task runs in an empty directory rather than a checkout, fetching artifacts fails there, and artifacts it publishes land in the current directory.
- A tab opened while the boss had no pipelines keeps saying so at `/` after a repo fetch finds some, until a reload: its document named none (`Boot::first`).
- Retention deletes logs and task artifacts, never runs: the grid keeps a row for every run forever.
- A broken worker→boss stream fails the task, unless the worker said it was stopping; the worker keeps no state to ask about it afterwards.
- A task killed mid-line-burst (its timeout, a cancel, the boss hanging up) loses what it printed in its last 20 ms: the worker holds lines that long to send them together, and the hang-up drops them. A task that hangs printed its last line long before, so its log still says where it was.
- A run the boss goes on with after its own restart reports to the forge without a link to the pipeline page: the link comes from the request that started the run, which is gone.
- A worker killed with SIGKILL leaves its python task processes running (containers and VMs are cleaned on the next start).
- A sweep waits a minute (`HOLD_GRACE`) after the last hold on its worker ended. A boss that stays down longer than that while a run of its is between stages lets the sweep go on; the run, resumed, then finds no image an earlier stage built on that worker. A restart takes seconds.
- Sweeps keep `cache()`'s caches and the vm images: nothing prunes those, so a worker's caches still grow with every new key. Disk is measured where `/var/tmp/bettertest` is: a docker data root on another filesystem (rootless docker in a home directory on its own partition) is pruned but not measured.
- A pipeline's `Sandbox` stays up on its worker between the stages that use it. A boss that dies meanwhile leaves it there until that worker restarts.
- Starting a sandbox and fetching a task's checkout have no time limit of their own: a worker that freezes during either holds the task until the run is cancelled. A running task's stream has one (45 s of silence).
- The binary's ssh is static musl, which knows users only from `/etc/passwd`: a worker running as a user that only LDAP or sssd knows (no nscd) cannot reach its VMs.
- The vm tools are GPL (qemu, e2fsprogs) and BSD (OpenSSH); their licenses are unpacked beside them, and their sources are the tarballs `tools.sh` names.
- Containers run the worker's own architecture only. Sibling VMs cannot talk to each other yet (qemu multicast-socket networking is the rootless way).
- Passwords cross the network in the clear unless the boss speaks HTTPS.
- Playwright's trace viewer needs a secure context for its service worker: over plain HTTP it works only for a browser at `localhost`. The artifact port has to be reachable by the browsers too.
- Browsers without `Sec-Fetch-Site` (Safari before 16.4) let a page in the artifacts' origin change things on the boss as whoever looks at it.
- A browser opens six HTTP/1.1 connections to a host for all its tabs and frames, and each tab in sight holds one, a task page two: six windows of the boss side by side (three of task pages) leave the next waiting.
- Passkeys need a browser that has WebAuthn's JSON helpers (`PublicKeyCredential.parseCreationOptionsFromJSON`, `toJSON`): Chrome and Edge 129, Firefox 119, recent Safari. Behind a reverse proxy that ends TLS, the boss sees plain HTTP and expects an `http://` origin, so passkeys fail there.
- Passkey ceremonies require user verification (a PIN, fingerprint or unlocked phone), as webauthn-rs does for passkeys: a security key without a PIN set cannot be one.
- Anyone can start passkey logins, so someone flooding them can fill the 10 000 ceremonies and keep passkey logins out for five minutes; passwords and certificates still work.
- The .p12 uses OpenSSL 3's default encryption (AES-256, PBKDF2), which current browsers and OSes import; some old ones (macOS before 10.15) only take the legacy 3DES kind.
- Secrets are plain text in the 0666 db, and a container task's file is readable by any user of the worker who knows the container's id: they keep secrets from the pages and logs, not from the machines' other users.
- Short run ids can collide at scale; display only (links use the full uuid). Lengthen the prefix when ambiguous, like git, if it ever matters.

## Roadmap and ideas

- Warm sandbox pools, `max_parallel` per stage.
- A test that enforces the CA-store rule.
- A smaller static binary.
- Scheduled runs; multiple workers with worker selection; reserved dev workers the boss skips.
- Worker enrollment that needs only ssh; reaching workers through ssh port forwarding instead of exposing them.
- Interactive debugging: `ipdb` in a task turns the cell purple and offers a terminal in the browser (libghostty) or an ssh command into the worker's python process.
- Regex filters to hide noisy log lines. Hover tooltips on cells. Disabled tasks. A file watcher on pipedefs (all three were prototyped once; the code is gone).
- Builds and artifacts with caching, flake detection, GitHub integration, PR events.
- Pruning old cache keys on workers (`cache()` keeps every key it made).
- Retention for runs themselves (their grid rows and task rows), at five-year scale.
