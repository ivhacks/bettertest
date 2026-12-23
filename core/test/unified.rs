// End to end: the real bettertest binary runs `unified`, each in a container of its own, so its db,
// its ports and the containers its worker sweeps away at startup are that container's, never this
// machine's or another test's. Cargo sets CARGO_BIN_EXE only for an integration test, which is why
// this file is one (`[[test]]` in core/Cargo.toml), though it lives in test/ beside the others.

use bettertest_shared::{Live, Run, RunState, TaskSnapshot, Worker};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// debian:trixie with python3, which the boss parses pipedefs with and the worker runs tasks in.
const IMAGE: &str = "bettertest-test-python";
const LOCAL_WORKER: &str = "http://[::1]:7358";
const PLAYWRIGHT: &str = include_str!("../../.bettertest/playwright.Dockerfile");

/// An artifact image on the wire: a JSON object, beside a docker image name, which stays a string.
const ARTIFACT_IMAGE: &str = r#""image":{"stage":"Build","task":"app_image","name":"app.tar"}"#;
const NAME_IMAGE: &str = r#""image":"debian:trixie""#;

const ARTIFACT_PIPEDEF: &str = r#"from bettertest import Artifact, Labels, Sandbox, Stage, task


class Label(Labels):
    x86 = "x86"


class Build(Stage):
    @task(labels=[Label.x86], image="debian:trixie")
    def app_image():
        pass


BOX = Sandbox(labels=[Label.x86], image=Artifact(Build.app_image, "app.tar"))


class Package(Stage):
    @task(labels=[Label.x86], image=Artifact(Build.app_image, "app.tar"))
    def boot():
        pass

    @task(sandbox=BOX)
    def in_box():
        pass
"#;

fn arch_label() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "arm"
    } else {
        "x86"
    }
}

/// Docker is the one thing the tests need from the machine. Without it this fails saying so.
fn require_docker() {
    let info = Command::new("docker")
        .args(["info", "--format", "{{.ServerVersion}}"])
        .output();
    let why = match info {
        Ok(out) if out.status.success() => return,
        Ok(out) => String::from_utf8_lossy(&out.stderr).trim().to_string(),
        Err(e) => format!("could not run docker: {e}"),
    };
    panic!(
        "this test needs docker, the one thing the tests need from the machine: install it and \
         start its daemon, as the cloud VM's start script does. docker info said: {why}"
    );
}

fn docker(args: &[&str]) -> String {
    let out = Command::new("docker").args(args).output().unwrap();
    assert!(
        out.status.success(),
        "docker {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn image_ready() -> bool {
    Command::new("docker")
        .args(["image", "inspect", IMAGE])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn build_image() {
    // Three tests build this at once. Docker's tag of one name races: the loser exits with
    // "already exists" while the image is not visible yet. Wait for the one that won.
    for _ in 0..40 {
        if image_ready() {
            return;
        }
        let mut build = Command::new("docker")
            .args(["buildx", "build", "--load", "--quiet", "--tag", IMAGE, "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // curl is what the homepage's one-line command uses, and what that script uses to fetch the binary.
        let dockerfile = b"FROM debian:trixie\nRUN apt-get update && apt-get install -y --no-install-recommends python3 curl && rm -rf /var/lib/apt/lists/*\n";
        build.stdin.take().unwrap().write_all(dockerfile).unwrap();
        let out = build.wait_with_output().unwrap();
        if out.status.success() || image_ready() {
            return;
        }
        let err = String::from_utf8_lossy(&out.stderr);
        if !err.contains("already exists") {
            panic!("could not build {IMAGE}: {err}");
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    panic!("could not build {IMAGE}");
}

/// A pipedef whose one task asks only for this machine's architecture label, in a fresh directory.
fn pipedef_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bettertest-unified-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).unwrap();
    let source = r#"
from bettertest import Labels, Stage, task


class Label(Labels):
    LABEL = "LABEL"


class Hello(Stage):
    labels = (Label.LABEL,)

    @task()
    def world():
        print("hello, world")
"#
    .replace("LABEL", arch_label());
    fs::write(dir.join("hello.py"), source).unwrap();
    dir
}

/// A docker network of its own, so containers reach each other by name.
struct Network(String);

impl Network {
    fn new() -> Self {
        let name = format!("bettertest-unified-{}", uuid::Uuid::new_v4());
        docker(&["network", "create", &name]);
        Network(name)
    }
}

impl Drop for Network {
    fn drop(&mut self) {
        let _ = Command::new("docker")
            .args(["network", "rm", &self.0])
            .output();
    }
}

/// `bettertest <args>` in a container, removed when dropped.
struct Container(String);

impl Container {
    fn start(network: &Network, alias: &str, pipedefs: &Path, args: &[&str]) -> Self {
        Self::start_with(network, alias, pipedefs, args, &[])
    }

    /// `volumes` are extra `--volume` arguments. A debug build reads the web UI from its build
    /// directory (the files a release build embeds), so a test of that UI mounts the directory there.
    fn start_with(
        network: &Network,
        alias: &str,
        pipedefs: &Path,
        args: &[&str],
        volumes: &[&str],
    ) -> Self {
        let name = format!("bettertest-unified-{}", uuid::Uuid::new_v4());
        let binary = format!(
            "{}:/usr/bin/bettertest:ro",
            env!("CARGO_BIN_EXE_bettertest")
        );
        let pipedefs = format!("{}:/pipedefs:ro,z", pipedefs.display());
        let mut run = vec![
            "run",
            "--detach",
            "--init",
            "--name",
            &name,
            "--network",
            &network.0,
            "--network-alias",
            alias,
            // The worker listens on [::], and docker turns IPv6 off in a container by default.
            "--sysctl",
            "net.ipv6.conf.all.disable_ipv6=0",
            "--publish",
            "127.0.0.1::7357",
            "--volume",
            &binary,
            "--volume",
            &pipedefs,
        ];
        for volume in volumes {
            run.push("--volume");
            run.push(volume);
        }
        run.push(IMAGE);
        run.push("bettertest");
        run.extend_from_slice(args);
        docker(&run);
        Container(name)
    }

    /// The boss, as this machine reaches it. A restart may move it.
    fn boss(&self) -> String {
        let port = docker(&["port", &self.0, "7357/tcp"]);
        let port = port.lines().next().unwrap_or_default();
        format!("http://{port}")
    }

    fn logs(&self) -> String {
        let out = Command::new("docker")
            .args(["logs", &self.0])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr)
    }

    fn restart(&self) {
        docker(&["restart", &self.0]);
    }
}

impl Drop for Container {
    fn drop(&mut self) {
        let _ = Command::new("docker")
            .args(["rm", "--force", &self.0])
            .output();
    }
}

/// The workers the boss lists once `ready` holds, waiting up to 30 s for it: the boss takes a
/// moment to start, and a worker's `worker` event a moment to arrive.
async fn workers_once(container: &Container, ready: impl Fn(&[Worker]) -> bool) -> Vec<Worker> {
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut last = String::new();
    while Instant::now() < deadline {
        let reply = reqwest::get(format!("{}/api/workers", container.boss())).await;
        match reply {
            Ok(reply) => {
                let text = reply.text().await.unwrap_or_default();
                if let Ok(workers) = serde_json::from_str::<Vec<Worker>>(&text)
                    && ready(&workers)
                {
                    return workers;
                }
                last = text;
            }
            Err(e) => last = e.to_string(),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("workers never ready; last: {last}\n{}", container.logs());
}

fn up_with_label(worker: &Worker) -> bool {
    let labels = worker.info.as_ref().map(|info| info.labels.as_slice());
    worker.problem.is_none() && labels.unwrap_or_default().iter().any(|l| l == arch_label())
}

/// The worker task `id` ran on, as the first message of its page's stream says.
async fn task_worker(container: &Container, id: uuid::Uuid) -> Option<String> {
    let url = format!("{}/api/task/{id}/events", container.boss());
    let mut response = reqwest::get(url).await.unwrap();
    let mut text = String::new();
    while !text.contains("\n\n") {
        let chunk = response.chunk().await.unwrap().expect("a message");
        text.push_str(std::str::from_utf8(&chunk).unwrap());
    }
    let data = text.split("\n\n").next().unwrap();
    // After the boss's build, which every snapshot names.
    let data = data.split_once("\ndata: ").unwrap().1;
    match serde_json::from_str(data).unwrap() {
        Live::Snapshot(TaskSnapshot { worker, .. }) => worker,
        Live::Event(event) => panic!("expected a snapshot first, got {event:?}"),
    }
}

/// The key the worker in `container` made when it started, waiting up to 30 s for it to start.
async fn key_of(container: &Container) -> String {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let cat = Command::new("docker")
            .args([
                "exec",
                &container.0,
                "cat",
                "/var/tmp/bettertest/worker-key",
            ])
            .output()
            .unwrap();
        if cat.status.success() {
            return String::from_utf8_lossy(&cat.stdout).trim().to_string();
        }
        assert!(Instant::now() < deadline, "no key\n{}", container.logs());
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Adds the worker at `url` to the boss in `container`, with `key`, as New Worker does.
async fn add_worker(container: &Container, url: &str, key: &str) {
    let reply = reqwest::Client::new()
        .post(format!("{}/api/add-worker", container.boss()))
        .json(&serde_json::json!({ "url": url, "key": key }))
        .send()
        .await
        .unwrap();
    assert!(
        reply.status().is_success(),
        "{reply:?}\n{}",
        container.logs()
    );
}

#[tokio::test]
async fn unified_alone_enrolls_its_worker_and_runs() {
    build_image();
    let pipedefs = pipedef_dir();
    let network = Network::new();
    let unified = Container::start(&network, "unified", &pipedefs, &["unified", "/pipedefs"]);

    let workers = workers_once(&unified, |w| w.len() == 1 && up_with_label(&w[0])).await;
    assert_eq!(workers[0].url, LOCAL_WORKER);

    // A pipeline that asks only for a label runs, on that worker, with nothing enrolled by hand.
    let client = reqwest::Client::new();
    let reply = client
        .post(format!("{}/api/start-run/hello", unified.boss()))
        .send()
        .await
        .unwrap();
    assert!(reply.status().is_success(), "{reply:?}\n{}", unified.logs());
    let run: Run = reply.json().await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    let run = loop {
        let url = format!("{}/api/run/{}", unified.boss(), run.id);
        let now: Run = client.get(url).send().await.unwrap().json().await.unwrap();
        if now.state != RunState::Running {
            break now;
        }
        assert!(
            Instant::now() < deadline,
            "run still going\n{}",
            unified.logs()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let task = &run.stages[0].tasks[0];
    let url = format!("{}/api/task/{}/log", unified.boss(), task.id);
    let log = client.get(url).send().await.unwrap().text().await.unwrap();
    assert_eq!(run.state, RunState::Pass, "{log}\n{}", unified.logs());
    let worker = task_worker(&unified, task.id).await;
    assert_eq!(worker.as_deref(), Some(LOCAL_WORKER), "{log}");
    assert!(log.contains("hello, world"), "{log}");

    // Adding the url it already enrolled leaves one row.
    add_worker(&unified, LOCAL_WORKER, &key_of(&unified).await).await;
    let workers = workers_once(&unified, |_| true).await;
    assert_eq!(workers.len(), 1, "{workers:?}");

    // So does a restart, which reads that row back and enrolls the same url again.
    unified.restart();
    let workers = workers_once(&unified, |w| w.iter().any(up_with_label)).await;
    assert_eq!(workers.len(), 1, "{workers:?}");
    assert_eq!(workers[0].url, LOCAL_WORKER);
    let _ = fs::remove_dir_all(pipedefs);
}

#[tokio::test]
async fn unified_plus_one_worker_lists_both() {
    build_image();
    let pipedefs = pipedef_dir();
    let network = Network::new();
    let unified = Container::start(&network, "unified", &pipedefs, &["unified", "/pipedefs"]);
    let extra = Container::start(&network, "extra", &pipedefs, &["worker"]);
    workers_once(&unified, |w| w.len() == 1).await;

    // A worker refuses a boss that does not show it its key, and its row says what to do.
    add_worker(&unified, "http://extra:7358", "notitskey").await;
    let refused = |w: &Worker| {
        let says = "http://extra:7358 refuses this boss: it needs the worker's key, the one in \
                    /var/tmp/bettertest/worker-key on its machine. Give it with New Worker and \
                    this url";
        w.url == "http://extra:7358" && w.info.is_none() && w.problem.as_deref() == Some(says)
    };
    workers_once(&unified, |w| w.iter().any(refused)).await;
    add_worker(&unified, "http://extra:7358", &key_of(&extra).await).await;
    let workers = workers_once(&unified, |w| w.len() == 2 && w.iter().all(up_with_label)).await;
    let mut urls: Vec<&str> = workers.iter().map(|w| w.url.as_str()).collect();
    urls.sort();
    assert_eq!(urls, ["http://[::1]:7358", "http://extra:7358"]);
    let _ = fs::remove_dir_all(pipedefs);
}

/// A pipedef whose second stage sleeps long enough to restart things under it, in a fresh
/// directory.
fn slow_pipedef_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bettertest-unified-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).unwrap();
    let source = r#"
import time

from bettertest import Labels, Stage, task


class Label(Labels):
    LABEL = "LABEL"


class First(Stage):
    labels = (Label.LABEL,)

    @task()
    def quick():
        print("quick")


class Slow(Stage):
    labels = (Label.LABEL,)

    @task()
    def sleepy():
        print("sleeping")
        time.sleep(10)
        print("woke")
"#
    .replace("LABEL", arch_label());
    fs::write(dir.join("slow.py"), source).unwrap();
    dir
}

/// GET `path` of `container`'s boss, waiting while it restarts.
async fn get(container: &Container, path: &str) -> reqwest::Response {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        match reqwest::get(format!("{}{path}", container.boss())).await {
            Ok(reply) if reply.status().is_success() => return reply,
            reply => assert!(
                Instant::now() < deadline,
                "GET {path}: {reply:?}\n{}",
                container.logs()
            ),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn start_run(container: &Container, pipeline: &str) -> Run {
    let reply = reqwest::Client::new()
        .post(format!("{}/api/start-run/{pipeline}", container.boss()))
        .send()
        .await
        .unwrap();
    assert!(
        reply.status().is_success(),
        "{reply:?}\n{}",
        container.logs()
    );
    reply.json().await.unwrap()
}

async fn task_log(container: &Container, task: uuid::Uuid) -> String {
    let log = get(container, &format!("/api/task/{task}/log")).await;
    log.text().await.unwrap()
}

/// Waits until task `task` has printed `line` `times` times in all.
async fn until_printed(container: &Container, task: uuid::Uuid, line: &str, times: usize) {
    let deadline = Instant::now() + Duration::from_secs(150);
    loop {
        let log = task_log(container, task).await;
        if log.lines().filter(|l| *l == line).count() >= times {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{line:?} not {times} times in\n{log}\n{}",
            container.logs()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Run `id` once it is over.
async fn until_over(container: &Container, id: uuid::Uuid) -> Run {
    let deadline = Instant::now() + Duration::from_secs(150);
    loop {
        let run: Run = get(container, &format!("/api/run/{id}"))
            .await
            .json()
            .await
            .unwrap();
        if run.state != RunState::Running {
            return run;
        }
        assert!(
            Instant::now() < deadline,
            "run still going\n{}",
            container.logs()
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// A deploy restarts the boss and the worker while runs are going: the first runs its slow task,
/// the second waits for the worker's one slot. Neither fails for it. The worker restarted alone
/// tells the boss, which runs the task it cut short again once the worker is back. Restarted
/// together, as `systemctl restart bettertest-boss bettertest-worker` does, they leave runs the new
/// boss goes on with. Both runs pass, and the slow task ran to its end only once.
#[tokio::test]
async fn runs_go_on_through_restarts_of_the_boss_and_the_worker() {
    build_image();
    let pipedefs = slow_pipedef_dir();
    let network = Network::new();
    let boss = Container::start(&network, "boss", &pipedefs, &["boss", "/pipedefs"]);
    let worker = Container::start(&network, "worker", &pipedefs, &["worker"]);
    add_worker(&boss, "http://worker:7358", &key_of(&worker).await).await;
    workers_once(&boss, |w| w.iter().any(up_with_label)).await;
    let first = start_run(&boss, "slow").await;
    let second = start_run(&boss, "slow").await;
    let sleepy = first.stages[1].tasks[0].id;

    until_printed(&boss, sleepy, "sleeping", 1).await;
    worker.restart();
    until_printed(&boss, sleepy, "sleeping", 2).await;
    std::thread::scope(|both| {
        both.spawn(|| worker.restart());
        boss.restart();
    });

    for run in [&first, &second] {
        let over = until_over(&boss, run.id).await;
        let mut logs = String::new();
        for task in over.stages.iter().flat_map(|s| &s.tasks) {
            logs += &task_log(&boss, task.id).await;
        }
        assert_eq!(over.state, RunState::Pass, "{logs}\n{}", boss.logs());
    }
    let log = task_log(&boss, sleepy).await;
    let printed = |line: &str| log.lines().filter(|l| *l == line).count();
    assert_eq!((printed("sleeping"), printed("woke")), (3, 1), "{log}");
    assert!(
        log.contains("http://worker:7358 is restarting: running this again"),
        "{log}"
    );
    let _ = fs::remove_dir_all(pipedefs);
}

/// Boss and worker in one process, restarted under a running task: the worker tells the boss in it,
/// the process exits, and the boss that starts goes on with the run, which passes.
#[tokio::test]
async fn unified_restarted_mid_run_goes_on_and_passes() {
    build_image();
    let pipedefs = slow_pipedef_dir();
    let network = Network::new();
    let unified = Container::start(&network, "unified", &pipedefs, &["unified", "/pipedefs"]);
    workers_once(&unified, |w| w.iter().any(up_with_label)).await;
    let run = start_run(&unified, "slow").await;
    let sleepy = run.stages[1].tasks[0].id;
    until_printed(&unified, sleepy, "sleeping", 1).await;
    let restarting = Instant::now();
    unified.restart();
    // It stopped on SIGTERM, rather than being killed 10 s later.
    assert!(
        restarting.elapsed() < Duration::from_secs(8),
        "{}",
        unified.logs()
    );
    let over = until_over(&unified, run.id).await;
    let log = task_log(&unified, sleepy).await;
    assert_eq!(over.state, RunState::Pass, "{log}\n{}", unified.logs());
    let printed = |line: &str| log.lines().filter(|l| *l == line).count();
    assert_eq!((printed("sleeping"), printed("woke")), (2, 1), "{log}");
    let _ = fs::remove_dir_all(pipedefs);
}

fn machine_arch() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "aarch64"
    } else {
        "x86_64"
    }
}

/// A container whose command is a shell script, not the mounted binary: the machine the homepage's
/// command lands on.
fn run_script(network: &Network, command: &str) -> Container {
    let name = format!("bettertest-unified-{}", uuid::Uuid::new_v4());
    docker(&[
        "run",
        "--detach",
        "--init",
        "--name",
        &name,
        "--network",
        &network.0,
        "--sysctl",
        "net.ipv6.conf.all.disable_ipv6=0",
        "--publish",
        "127.0.0.1::7357",
        // A terminal, as the command is pasted into. On a pipe, stdout stays buffered and the two
        // links never reach `docker logs`.
        "--tty",
        IMAGE,
        "sh",
        "-c",
        command,
    ]);
    Container(name)
}

async fn http(url: &str) -> reqwest::Response {
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut last = String::new();
    while Instant::now() < deadline {
        match reqwest::get(url).await {
            Ok(reply) => return reply,
            Err(e) => last = e.to_string(),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("GET {url}: {last}");
}

async fn curl_in(container: &Container, url: &str) -> String {
    curl_with(container, &[], url).await
}

/// curl `url` in `container`, with `args` before it.
async fn curl_with(container: &Container, args: &[&str], url: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut last = String::new();
    while Instant::now() < deadline {
        let out = Command::new("docker")
            .args(["exec", &container.0, "curl", "-fsS"])
            .args(args)
            .arg(url)
            .output()
            .unwrap();
        last = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        if out.status.success() {
            return last;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    panic!("curl {url} failed: {last}\n{}", container.logs());
}

/// The homepage command, pointed at a boss built from this commit: it downloads, installs, and runs
/// unified with the example pipeline. Both links it prints answer. The other architecture is
/// downloaded and not run.
#[tokio::test]
async fn the_install_command_runs_unified_and_both_links_answer() {
    build_image();
    let native = machine_arch();
    let other = if native == "aarch64" {
        "x86_64"
    } else {
        "aarch64"
    };
    let pipedefs = pipedef_dir();
    let network = Network::new();
    let origin = Container::start(&network, "origin", &pipedefs, &["boss", "/pipedefs"]);
    let base = origin.boss();
    let script = http(&format!("{base}/install.sh?arch={native}"))
        .await
        .text()
        .await
        .unwrap();
    assert!(
        script.contains(&format!("{base}/dl/bettertest-{native}")),
        "{script}"
    );
    assert!(
        script.contains(&format!("Label.{}", arch_label())),
        "{script}"
    );
    assert!(script.contains("unified"), "{script}");
    let arm = http(&format!("{base}/install.sh?arch=aarch64"))
        .await
        .text()
        .await
        .unwrap();
    assert!(arm.contains("/dl/bettertest-aarch64"), "{arm}");
    assert!(arm.contains("Label.arm"), "{arm}");
    let bad = http(&format!("{base}/install.sh?arch=nope")).await;
    assert_eq!(bad.status(), 400, "{bad:?}");

    docker(&[
        "exec",
        &origin.0,
        "sh",
        "-c",
        &format!(
            "mkdir -p /var/tmp/bettertest/dl \
             && cp /usr/bin/bettertest /var/tmp/bettertest/dl/bettertest-{native} \
             && printf 'not-the-native-binary\\n' > /var/tmp/bettertest/dl/bettertest-{other}"
        ),
    ]);
    let got = http(&format!("{base}/dl/bettertest-{native}")).await;
    assert!(got.status().is_success(), "{got:?}");
    let bytes = got.bytes().await.unwrap();
    assert!(
        bytes.starts_with(b"\x7fELF"),
        "the download is not a binary"
    );
    let other_bytes = http(&format!("{base}/dl/bettertest-{other}"))
        .await
        .bytes()
        .await
        .unwrap();
    assert_eq!(&other_bytes[..], b"not-the-native-binary\n");

    // The same command the homepage shows, with this boss's host instead of the live one.
    let guest = run_script(
        &network,
        &format!("curl -fsSL 'http://origin:7357/install.sh?arch={native}' | sh"),
    );
    let logs = {
        let deadline = Instant::now() + Duration::from_secs(90);
        loop {
            let logs = guest.logs();
            if logs.contains("boss web ui at http://[::1]:7357")
                && logs.contains("worker listening on http://[::1]:7358")
            {
                break logs;
            }
            assert!(
                Instant::now() < deadline,
                "unified never printed both links\n{logs}"
            );
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    };
    // The two links the binary printed. The boss there is serving the example pipeline (its web
    // page is the release binary's embedded UI; a debug binary reads that UI from the build
    // directory, which this container does not have). The worker answers its health check.
    let pipelines = curl_in(&guest, "http://[::1]:7357/api/pipelines").await;
    assert!(pipelines.contains("hello"), "{pipelines}\n{logs}");
    // To a caller that shows the worker its key, and to nobody else.
    let key = key_of(&guest).await;
    let shown = format!("authorization: Bearer {key}");
    let health = curl_with(&guest, &["-H", &shown], "http://[::1]:7358/health").await;
    assert!(health.contains("ok"), "{health}\n{logs}");
    let keyless = Command::new("docker")
        .args(["exec", &guest.0, "curl", "-sS", "-w", " %{http_code}"])
        .arg("http://[::1]:7358/health")
        .output()
        .unwrap();
    let keyless = String::from_utf8_lossy(&keyless.stdout).into_owned();
    assert!(keyless.ends_with(" 401"), "{keyless}");

    let workers = workers_once(&guest, |w| w.iter().any(up_with_label)).await;
    assert_eq!(workers.len(), 1, "{workers:?}\n{}", guest.logs());
    let client = reqwest::Client::new();
    let reply = client
        .post(format!("{}/api/start-run/hello", guest.boss()))
        .send()
        .await
        .unwrap();
    assert!(reply.status().is_success(), "{reply:?}\n{}", guest.logs());
    let run: Run = reply.json().await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    let run = loop {
        let now: Run = client
            .get(format!("{}/api/run/{}", guest.boss(), run.id))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if now.state != RunState::Running {
            break now;
        }
        assert!(
            Instant::now() < deadline,
            "run still going\n{}",
            guest.logs()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let task = &run.stages[0].tasks[0];
    let log = client
        .get(format!("{}/api/task/{}/log", guest.boss(), task.id))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(run.state, RunState::Pass, "{log}\n{}", guest.logs());
    assert!(log.contains("hello, world"), "{log}");
    let _ = fs::remove_dir_all(pipedefs);
}

/// What systemd does to stop or restart the worker's unit (`KillMode=mixed`): SIGTERM to the worker
/// alone, then, once it has exited, whatever is still running in the unit is left over ("Found
/// left-over process ... (python3)"). Its tasks, the processes they started and the pythons that
/// fork them all have to be gone by the time the worker exits.
#[tokio::test]
async fn a_stopped_worker_leaves_no_process_behind() {
    build_image();
    let pipedefs =
        std::env::temp_dir().join(format!("bettertest-unified-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&pipedefs).unwrap();
    let pipedef = r#"
import subprocess
import time

from bettertest import Labels, Stage, task


class Label(Labels):
    LABEL = "LABEL"


class T(Stage):
    labels = (Label.LABEL,)

    @task()
    def sleepy():
        subprocess.Popen(["sleep", "300"])
        print("started")
        time.sleep(300)
"#
    .replace("LABEL", arch_label());
    fs::write(pipedefs.join("sleepy.py"), pipedef).unwrap();
    // The container's own processes are tini (1), this script and dispatch. Anything else still
    // running once the worker has exited is the worker's.
    let script = r#"
        bettertest worker > /worker.log 2>&1 & worker=$!
        until grep -q listening /worker.log; do sleep 0.1; done
        bettertest dispatch /pipedefs/sleepy.py --stage T --task sleepy \
            --worker 'http://[::1]:7358' > /dispatch.log 2>&1 & dispatch=$!
        until grep -q started /dispatch.log; do sleep 0.1; done
        kill -TERM $worker
        wait $worker
        echo "worker exited: $?"
        for proc in /proc/[0-9]*; do
            pid=${proc#/proc/}
            case $pid in 1|$$|$dispatch) continue ;; esac
            echo "left over: $pid $(cat $proc/comm 2>/dev/null)"
        done
        echo listed
        cat /worker.log /dispatch.log
        sleep infinity
    "#;
    let name = format!("bettertest-unified-{}", uuid::Uuid::new_v4());
    let binary = format!(
        "{}:/usr/bin/bettertest:ro",
        env!("CARGO_BIN_EXE_bettertest")
    );
    let mount = format!("{}:/pipedefs:ro,z", pipedefs.display());
    docker(&[
        "run",
        "--detach",
        "--init",
        "--name",
        &name,
        // The worker listens on [::], and docker turns IPv6 off in a container by default.
        "--sysctl",
        "net.ipv6.conf.all.disable_ipv6=0",
        "--volume",
        &binary,
        "--volume",
        &mount,
        IMAGE,
        "sh",
        "-c",
        script,
    ]);
    let container = Container(name);
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut logs = container.logs();
    while !logs.contains("listed") {
        assert!(Instant::now() < deadline, "{logs}");
        tokio::time::sleep(Duration::from_millis(200)).await;
        logs = container.logs();
    }
    assert!(logs.contains("worker exited: 0"), "{logs}");
    assert!(!logs.contains("left over"), "{logs}");
    let _ = fs::remove_dir_all(pipedefs);
}

/// A container whose process the kernel holds in uninterruptible sleep (state D: a filesystem
/// that never finishes a write) cannot be killed, and `docker rm --force` tries for 12 s before it
/// fails. The worker starts serving meanwhile. A `docker` of the test's own stands in for that
/// one: it lists a leftover, and its `rm` hangs.
#[tokio::test]
async fn a_leftover_container_that_will_not_die_does_not_hold_up_the_worker() {
    build_image();
    let script = r#"
        mkdir /fake
        printf '#!/bin/sh\ncase $1 in ps) echo 0123456789ab ;; rm) echo "rm $*" > /rm; sleep 300 ;; esac\n' > /fake/docker
        chmod +x /fake/docker
        PATH=/fake:$PATH bettertest worker > /worker.log 2>&1 &
        started=$(date +%s)
        until grep -q listening /worker.log; do sleep 0.1; done
        echo "listening after $(( $(date +%s) - started ))s"
        until [ -e /rm ]; do sleep 0.1; done
        cat /worker.log /rm
        sleep infinity
    "#;
    let name = format!("bettertest-unified-{}", uuid::Uuid::new_v4());
    let binary = format!(
        "{}:/usr/bin/bettertest:ro",
        env!("CARGO_BIN_EXE_bettertest")
    );
    docker(&[
        "run",
        "--detach",
        "--init",
        "--name",
        &name,
        "--sysctl",
        "net.ipv6.conf.all.disable_ipv6=0",
        "--volume",
        &binary,
        IMAGE,
        "sh",
        "-c",
        script,
    ]);
    let container = Container(name);
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut logs = container.logs();
    while !logs.contains("listening after") {
        assert!(Instant::now() < deadline, "{logs}");
        tokio::time::sleep(Duration::from_millis(200)).await;
        logs = container.logs();
    }
    // The stand-in's rm never returns, and a worker that waited for it would not listen at all.
    let after = logs.split("listening after ").nth(1).unwrap_or_default();
    let seconds: u64 = after.split('s').next().unwrap().parse().unwrap();
    assert!(seconds < 10, "{logs}");
    assert!(logs.contains("removing 1 leftover containers"), "{logs}");
    assert!(
        logs.contains("rm rm --force --volumes 0123456789ab"),
        "{logs}"
    );
}

/// Issue #6: on a cold load, with the wasm, its JS and the fonts held back, the header and page are
/// already visibly painted, and the document with what blocks its rendering fits the first burst,
/// as this boss sends them. See frontend/test/first_paint.py.
#[tokio::test]
async fn the_first_burst_paints_the_shell_before_the_app_and_its_fonts() {
    require_docker();
    let dist = Path::new(env!("CARGO_MANIFEST_DIR")).join("../frontend/dist/index.html");
    assert!(
        dist.is_file(),
        "frontend/dist is missing: run ./build.sh (or frontend/build.sh) first"
    );
    build_image();
    playwright_image();
    let pipedefs = pipedef_dir();
    let network = Network::new();
    // A debug build reads the UI from the build directory, the files a release build embeds.
    let target = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../target")
        .canonicalize()
        .unwrap();
    let ui = format!("{}:{}:ro,z", target.display(), target.display());
    let unified = Container::start_with(
        &network,
        "unified",
        &pipedefs,
        &["unified", "/pipedefs"],
        &[&ui],
    );
    // The script runs hello for a task's page, so its worker has to be up.
    workers_once(&unified, |workers| workers.iter().any(up_with_label)).await;
    let mount = format!("{}:/repo:ro,z", repo_root());
    let status = Command::new("timeout")
        .args([
            "300",
            "docker",
            "run",
            "--rm",
            "--init",
            "--network",
            "host",
        ])
        .args(["--volume", &mount, "--workdir", "/repo"])
        .args([
            "bettertest-test-playwright",
            "python3",
            "frontend/test/first_paint.py",
            &unified.boss(),
        ])
        .status()
        .unwrap();
    let _ = fs::remove_dir_all(&pipedefs);
    assert!(
        status.success(),
        "the first burst did not paint the shell ({status})\n{}",
        unified.logs()
    );
}

fn repo_root() -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .canonicalize()
        .unwrap()
        .to_str()
        .unwrap()
        .to_string()
}

/// Playwright's image, the one the frontend's browser tests use.
fn playwright_image() {
    let mut build = Command::new("docker")
        .args([
            "buildx",
            "build",
            "--load",
            "--quiet",
            "--tag",
            "bettertest-test-playwright",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    build
        .stdin
        .take()
        .unwrap()
        .write_all(PLAYWRIGHT.as_bytes())
        .unwrap();
    let out = build.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "could not build the playwright image: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn artifact_pipedef_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bettertest-artifact-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("artifact.py"), ARTIFACT_PIPEDEF).unwrap();
    dir
}

async fn wait_for_pipelines(container: &Container) -> String {
    let url = container.boss();
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut last = String::new();
    while Instant::now() < deadline {
        match reqwest::get(format!("{url}/api/pipelines")).await {
            Ok(reply) => {
                last = reply.text().await.unwrap_or_default();
                if last.contains("artifact") {
                    return url;
                }
            }
            Err(e) => last = e.to_string(),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!(
        "boss never listed artifact; last: {last}\n{}",
        container.logs()
    );
}

async fn pipeline_events(boss: &str) -> String {
    let mut response = reqwest::Client::new()
        .get(format!("{boss}/api/events?first=artifact"))
        .header("accept-encoding", "identity")
        .send()
        .await
        .unwrap();
    assert!(response.status().is_success(), "{response:?} {boss}");
    let mut body = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if Instant::now() >= deadline || body.windows(7).any(|window| window == b"app.tar") {
            break;
        }
        let chunk = tokio::time::timeout(Duration::from_secs(5), response.chunk())
            .await
            .expect("the pipeline snapshot did not arrive");
        let Some(chunk) = chunk.unwrap() else { break };
        if chunk.is_empty() {
            break;
        }
        body.extend_from_slice(&chunk);
    }
    String::from_utf8_lossy(&body).into_owned()
}

/// An artifact image is a JSON object on the wire, and a name is a string. The page draws that
/// pipeline from the wasm this build took from frontend/dist: embedded in a release build, read
/// from the build directory in a debug one. A frontend built when an image was only a string stops
/// at "could not read a message from the boss".
#[tokio::test]
async fn the_page_reads_an_artifact_image_from_the_boss() {
    require_docker();
    let dist = Path::new(env!("CARGO_MANIFEST_DIR")).join("../frontend/dist/index.html");
    assert!(
        dist.is_file(),
        "frontend/dist is missing: run ./build.sh (or frontend/build.sh) first"
    );
    build_image();
    playwright_image();
    let pipedefs = artifact_pipedef_dir();
    let network = Network::new();
    // Debug builds read the UI from the build directory instead of embedding it. That directory
    // is the copy of frontend/dist a release build embeds, so the page is that wasm.
    let target = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../target")
        .canonicalize()
        .unwrap();
    let ui = format!("{}:{}:ro,z", target.display(), target.display());
    let boss = Container::start_with(
        &network,
        "artifact",
        &pipedefs,
        &["boss", "/pipedefs"],
        &[&ui],
    );
    let url = wait_for_pipelines(&boss).await;
    let events = pipeline_events(&url).await;
    assert!(
        events.contains(ARTIFACT_IMAGE),
        "the boss did not send an artifact image as a JSON object, so a frontend that still \
         expects a string would not fail here\n{events}"
    );
    assert!(
        events.contains(NAME_IMAGE),
        "the boss did not send a plain image name\n{events}"
    );
    // The boss is published on the host's loopback. The browser runs in its own container and
    // reaches that port on the host's network.
    let mount = format!("{}:/repo:ro,z", repo_root());
    let status = Command::new("timeout")
        .args([
            "180",
            "docker",
            "run",
            "--rm",
            "--init",
            "--network",
            "host",
        ])
        .args(["--volume", &mount, "--workdir", "/repo"])
        .args([
            "bettertest-test-playwright",
            "python3",
            "frontend/test/artifact_image.py",
            &url,
        ])
        .status()
        .unwrap();
    let _ = fs::remove_dir_all(&pipedefs);
    assert!(
        status.success(),
        "the page did not read the artifact image ({status})\n{}",
        boss.logs()
    );
}

/// A worker in a container of its own, run as a user whose login shell is nologin, with `SHELL`
/// set from that passwd entry as systemd does. The packages' `bettertest` user is that user.
fn nologin_worker(network: &Network, hostname: &str) -> Container {
    let name = format!("bettertest-unified-{}", uuid::Uuid::new_v4());
    let binary = format!(
        "{}:/usr/bin/bettertest:ro",
        env!("CARGO_BIN_EXE_bettertest")
    );
    // runuser does not set SHELL from passwd; systemd does. The start matches systemd.
    let start = "useradd --create-home --shell /usr/sbin/nologin worker && \
         mkdir -p /var/tmp/bettertest && chown worker:worker /var/tmp/bettertest && \
         exec runuser -u worker -- env SHELL=/usr/sbin/nologin /usr/bin/bettertest worker";
    docker(&[
        "run",
        "--detach",
        "--init",
        "--name",
        &name,
        "--hostname",
        hostname,
        "--network",
        &network.0,
        "--network-alias",
        hostname,
        "--sysctl",
        "net.ipv6.conf.all.disable_ipv6=0",
        "--volume",
        &binary,
        IMAGE,
        "sh",
        "-c",
        start,
    ]);
    Container(name)
}

fn hostname_of(container: &Container) -> String {
    docker(&["exec", &container.0, "hostname"])
}

/// The Terminal button on the workers page opens a shell on that worker, not on the boss. Boss
/// and worker are two containers, two machines. The worker runs as a nologin user, as the
/// packages do: execing `$SHELL` printed "This account is currently not available." and the
/// hostname never came back. Sibling qemu VMs cannot talk to each other, so the two machines
/// are these containers, as the rest of this file's harness is.
#[tokio::test]
async fn the_workers_page_terminal_runs_on_the_worker() {
    require_docker();
    let dist = Path::new(env!("CARGO_MANIFEST_DIR")).join("../frontend/dist/index.html");
    assert!(
        dist.is_file(),
        "frontend/dist is missing: run ./build.sh (or frontend/build.sh) first"
    );
    build_image();
    playwright_image();
    let pipedefs =
        std::env::temp_dir().join(format!("bettertest-terminal-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&pipedefs).unwrap();
    let network = Network::new();
    let target = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../target")
        .canonicalize()
        .unwrap();
    let ui = format!("{}:{}:ro,z", target.display(), target.display());
    let boss = Container::start_with(&network, "boss", &pipedefs, &["boss", "/pipedefs"], &[&ui]);
    let worker = nologin_worker(&network, "worker-vm");
    let url = {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            match reqwest::get(format!("{}/api/pipelines", boss.boss())).await {
                Ok(reply) if reply.status().is_success() => break boss.boss(),
                _ => {}
            }
            assert!(
                Instant::now() < deadline,
                "boss never answered\n{}",
                boss.logs()
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    add_worker(&boss, "http://worker-vm:7358", &key_of(&worker).await).await;
    workers_once(&boss, |w| w.iter().any(up_with_label)).await;
    let worker_host = hostname_of(&worker);
    let boss_host = hostname_of(&boss);
    assert_ne!(worker_host, boss_host);
    let mount = format!("{}:/repo:ro,z", repo_root());
    let status = Command::new("timeout")
        .args([
            "180",
            "docker",
            "run",
            "--rm",
            "--init",
            "--network",
            "host",
        ])
        .args(["--volume", &mount, "--workdir", "/repo"])
        .args([
            "bettertest-test-playwright",
            "python3",
            "frontend/test/worker_terminal_hosts.py",
            &url,
            &worker_host,
            &boss_host,
        ])
        .status()
        .unwrap();
    let _ = fs::remove_dir_all(&pipedefs);
    assert!(
        status.success(),
        "the workers page terminal did not run on the worker ({status})\nboss:\n{}\nworker:\n{}",
        boss.logs(),
        worker.logs()
    );
}
