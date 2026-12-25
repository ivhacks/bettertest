// Two qemu vms of bettertest's own: the boss in one, the worker in the other. Playwright opens
// the boss UI, clicks Terminal, and the command has to run on the worker vm. Cargo sets
// CARGO_BIN_EXE only for an integration test, which is why this file is one.
//
// The worker that boots those two vms runs in a container of its own, as unified.rs's do: a worker
// that starts removes what it takes for leftovers, in /var/tmp/bettertest and among docker's
// containers. Started on a machine that is a worker too, it removed the real worker's running tasks.
// Its container has its own files and network, and no docker, so it finds nothing of this machine's.
// Everything that talks to the vms (ssh, Playwright) runs in there with it.

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

// The image of this machine's architecture, so the vms run native rather than emulated.
const DEBIAN: &str = if cfg!(target_arch = "aarch64") {
    "https://cloud.debian.org/images/cloud/trixie/latest/debian-13-genericcloud-arm64.qcow2"
} else {
    "https://cloud.debian.org/images/cloud/trixie/latest/debian-13-genericcloud-amd64.qcow2"
};
const PLAYWRIGHT: &str = include_str!("../../.bettertest/playwright.Dockerfile");
const WORK: &str = "/var/tmp/bettertest";
/// A volume for the vm images the worker downloads, kept from one run of the test to the next.
const VM_IMAGES: &str = "bettertest-test-vm-images:/var/tmp/bettertest/vm-images";
/// How long anything in the vms may take to start: seconds with kvm, minutes without it.
const START_TIMEOUT: Duration = Duration::from_secs(300);

fn docker(args: &[&str]) -> String {
    let out = Command::new("docker").args(args).output().unwrap();
    assert!(
        out.status.success(),
        "docker {args:?}: {}\n{}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// The container of the worker that boots the vms, removed when dropped, and the vms with it.
struct Container(String);

impl Container {
    fn exec(&self, args: &[&str]) -> String {
        docker(&[&["exec", &self.0], args].concat())
    }

    /// Where this machine reaches `port` of the container.
    fn url(&self, port: u16) -> String {
        format!("http://{}", docker(&["port", &self.0, &port.to_string()]))
    }

    fn logs(&self) -> String {
        let out = Command::new("docker")
            .args(["logs", &self.0])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr)
    }
}

impl Drop for Container {
    fn drop(&mut self) {
        let _ = Command::new("docker")
            .args(["rm", "--force", &self.0])
            .output();
    }
}

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_bettertest")
}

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

fn repo_root() -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .canonicalize()
        .unwrap()
        .to_str()
        .unwrap()
        .to_string()
}

/// Starts the worker, in the playwright image, with this repo at the path it has here: the binary and
/// the web UI are copied from there into the vms.
async fn start_worker() -> Container {
    let name = format!("bettertest-test-terminal-{}", uuid::Uuid::new_v4());
    let root = repo_root();
    let repo = format!("{root}:{root}:ro,z");
    let mut run = vec!["run", "--detach", "--init", "--name", &name];
    // Without kvm, qemu emulates: slower, the same otherwise.
    if Path::new("/dev/kvm").exists() {
        run.extend(["--device", "/dev/kvm"]);
    }
    // The worker listens on [::], and docker turns IPv6 off in a container by default.
    run.extend(["--sysctl", "net.ipv6.conf.all.disable_ipv6=0"]);
    // The worker, and the boss once it is tunneled there.
    run.extend(["--publish", "127.0.0.1::7358"]);
    run.extend(["--publish", "127.0.0.1::7357"]);
    run.extend(["--volume", &repo, "--volume", VM_IMAGES]);
    run.extend(["bettertest-test-playwright", binary(), "worker"]);
    run.extend(["--tasks", "2"]);
    docker(&run);
    let worker = Container(name);

    let health = format!("{}/health", worker.url(7358));
    let deadline = Instant::now() + Duration::from_secs(30);
    // Any answer will do, a refusal for want of its key too: it listens once it has started.
    while reqwest::get(&health).await.is_err() {
        assert!(
            Instant::now() < deadline,
            "the worker never answered\n{}",
            worker.logs()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    worker
}

/// A vm the worker started.
struct Vm<'a> {
    worker: &'a Container,
    id: String,
    /// What ssh and scp are given to log in to it.
    ssh_options: String,
}

async fn start_vm(worker: &Container) -> Vm<'_> {
    let key = worker.exec(&["cat", &format!("{WORK}/worker-key")]);
    let reply = reqwest::Client::new()
        .post(format!("{}/start-vm", worker.url(7358)))
        .header("Authorization", format!("Bearer {key}"))
        .json(&serde_json::json!({ "image": DEBIAN }))
        .send()
        .await
        .unwrap();
    let status = reply.status();
    let body = reply.text().await.unwrap_or_default();
    assert!(
        status.is_success(),
        "start-vm {status}: {body}\n{}",
        worker.logs()
    );
    let started: serde_json::Value = serde_json::from_str(&body).unwrap();
    let id = started["id"].as_str().unwrap().to_string();
    let ssh_options = format!(
        "-F /dev/null -o IdentitiesOnly=yes -o IdentityAgent=none -o StrictHostKeyChecking=no \
         -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -i {WORK}/vms/{id}/key -o Port={}",
        ssh_port(worker, &id)
    );
    Vm {
        worker,
        id,
        ssh_options,
    }
}

/// The port the worker's qemu forwards to the ssh of vm `id`.
fn ssh_port(worker: &Container, id: &str) -> u16 {
    let pid = worker.exec(&["cat", &format!("{WORK}/vms/{id}/qemu.pid")]);
    let cmd = worker.exec(&["cat", &format!("/proc/{pid}/cmdline")]);
    let cmd = cmd.replace('\0', " ");
    let marker = "hostfwd=tcp:127.0.0.1:";
    let rest = cmd
        .split(marker)
        .nth(1)
        .unwrap_or_else(|| panic!("no ssh hostfwd in {cmd}"));
    rest.split("-:")
        .next()
        .unwrap()
        .parse()
        .unwrap_or_else(|_| panic!("ssh port in {cmd}"))
}

/// The path of the vm tool `name`, the binary's own, which the worker unpacked in its container.
fn tool(worker: &Container, name: &str) -> String {
    worker.exec(&["find", &format!("{WORK}/tools"), "-name", name])
}

impl Vm<'_> {
    fn ssh(&self, script: &str) -> String {
        let ssh = tool(self.worker, "ssh");
        let mut args = vec![ssh.as_str(), "-n"];
        args.extend(self.ssh_options.split_whitespace());
        args.extend(["bt@127.0.0.1", script]);
        self.worker.exec(&args)
    }

    fn scp(&self, from: &str, to: &str) {
        let (scp, ssh) = (tool(self.worker, "scp"), tool(self.worker, "ssh"));
        let to = format!("bt@127.0.0.1:{to}");
        // The carried scp looks for ssh at /usr/local/bin/ssh unless told otherwise.
        let mut args = vec![scp.as_str(), "-S", &ssh, "-r"];
        args.extend(self.ssh_options.split_whitespace());
        args.extend([from, &to]);
        self.worker.exec(&args);
    }

    fn lan_ip(&self) -> String {
        let addrs = self.ssh("ip -4 -o addr show");
        addrs
            .split_whitespace()
            .find(|w| w.starts_with("10.42.0."))
            .map(|w| w.split('/').next().unwrap().to_string())
            .unwrap_or_else(|| panic!("vm {} has no sibling LAN address:\n{addrs}", self.id))
    }

    fn copy_bettertest(&self) {
        self.ssh("mkdir -p /tmp/bt && chmod 777 /tmp/bt");
        self.scp(binary(), "/tmp/bt/bettertest");
        self.ssh("chmod 755 /tmp/bt/bettertest");
        // A debug boss reads the UI from the build directory whose path is compiled in.
        let ui = ui_dir();
        let parent = ui.parent().unwrap().display();
        self.ssh(&format!(
            "sudo mkdir -p {parent} && sudo chmod -R 777 {parent}"
        ));
        self.scp(ui.to_str().unwrap(), &format!("{parent}/"));
    }

    /// Puts port 7357 of this vm, the boss's, at the same port of the worker's container.
    fn tunnel_boss(&self) {
        let ssh = tool(self.worker, "ssh");
        let mut args = vec!["exec", "--detach", &self.worker.0, &ssh, "-N"];
        args.extend(["-L", "0.0.0.0:7357:127.0.0.1:7357"]);
        args.extend(self.ssh_options.split_whitespace());
        args.push("bt@127.0.0.1");
        docker(&args);
    }
}

fn ui_dir() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/debug/build/bettertest");
    let bin = fs::read(binary()).unwrap();
    let mut found = Vec::new();
    if let Ok(builds) = fs::read_dir(&root) {
        for build in builds.flatten() {
            let web = build.path().join("out/web");
            if web.join("index.html").is_file() {
                found.push(web);
            }
        }
    }
    found
        .into_iter()
        .find(|dir| {
            let path = dir.canonicalize().unwrap_or_else(|_| dir.clone());
            let needle = path.to_string_lossy();
            bin.windows(needle.len()).any(|w| w == needle.as_bytes())
        })
        .expect("debug UI is missing: cargo test builds it into target/debug/build")
}

/// The Terminal button on the workers page opens a shell on the worker vm, not on the boss vm.
/// The worker runs as a nologin user, as the packages do: execing `$SHELL` printed "This account
/// is currently not available." and the hostname never came back.
#[tokio::test]
async fn the_workers_page_terminal_runs_on_the_worker_vm() {
    require_docker();
    let dist = Path::new(env!("CARGO_MANIFEST_DIR")).join("../frontend/dist/index.html");
    assert!(
        dist.is_file(),
        "frontend/dist is missing: run ./build.sh (or frontend/build.sh) first"
    );
    playwright_image();
    let host = start_worker().await;
    // One after the other: the first downloads the image, the second uses the cache.
    let boss_vm = start_vm(&host).await;
    let worker_vm = start_vm(&host).await;

    let boss_host = boss_vm.ssh("hostname");
    let worker_host = worker_vm.ssh("hostname");
    assert_ne!(
        boss_host, worker_host,
        "the two vms need distinct hostnames"
    );
    let worker_lan = worker_vm.lan_ip();
    let boss_lan = boss_vm.lan_ip();
    assert_ne!(worker_lan, boss_lan);
    let ping = boss_vm.ssh(&format!("ping -c 1 -W 5 {worker_lan} && echo ping-ok"));
    assert!(
        ping.contains("ping-ok"),
        "boss vm cannot reach worker vm: {ping}"
    );

    boss_vm.copy_bettertest();
    worker_vm.copy_bettertest();

    boss_vm.ssh(
        "mkdir -p /tmp/pipedefs && \
         setsid -f /tmp/bt/bettertest boss --boss-port 7357 --artifact-port 7359 /tmp/pipedefs \
           </dev/null >/tmp/boss.log 2>&1",
    );
    worker_vm.ssh(
        "sudo useradd --create-home --shell /usr/sbin/nologin worker && \
         sudo mkdir -p /var/tmp/bettertest && sudo chown worker:worker /var/tmp/bettertest && \
         sudo cp /tmp/bt/bettertest /tmp/bt/bettertest-worker && \
         sudo chmod 755 /tmp/bt/bettertest-worker && \
         sudo runuser -u worker -- env SHELL=/usr/sbin/nologin \
           setsid -f /tmp/bt/bettertest-worker worker --worker-port 7358 \
           </dev/null >/tmp/worker.log 2>&1",
    );

    boss_vm.tunnel_boss();
    let boss = host.url(7357);
    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        if reqwest::get(format!("{boss}/api/pipelines"))
            .await
            .is_ok_and(|r| r.status().is_success())
        {
            break;
        }
        if Instant::now() >= deadline {
            let log = boss_vm.ssh("cat /tmp/boss.log || true");
            panic!("boss vm never answered\n{log}");
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    let key_deadline = Instant::now() + START_TIMEOUT;
    let worker_key = loop {
        let key = worker_vm.ssh("sudo cat /var/tmp/bettertest/worker-key 2>/dev/null || true");
        if !key.is_empty() {
            break key;
        }
        if Instant::now() >= key_deadline {
            let log = worker_vm.ssh("cat /tmp/worker.log || true");
            panic!("worker vm never wrote its key\n{log}");
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    };

    let add = reqwest::Client::new()
        .post(format!("{boss}/api/add-worker"))
        .json(&serde_json::json!({
            "url": format!("http://{worker_lan}:7358"),
            "key": worker_key,
        }))
        .send()
        .await
        .unwrap();
    assert!(add.status().is_success(), "{add:?}");

    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        let workers = reqwest::get(format!("{boss}/api/workers"))
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        if workers.contains(&worker_lan) && workers.contains("\"problem\":null") {
            break;
        }
        if Instant::now() >= deadline {
            panic!("boss never saw the worker vm up: {workers}");
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    let script = format!("{}/frontend/test/worker_terminal_hosts.py", repo_root());
    let status = Command::new("docker")
        .args(["exec", &host.0, "timeout", "180", "python3", &script])
        .args(["http://127.0.0.1:7357", &worker_host, &boss_host])
        .status()
        .unwrap();
    assert!(
        status.success(),
        "the workers page terminal did not run on the worker vm ({status})\nboss:\n{}\nworker:\n{}",
        boss_vm.ssh("cat /tmp/boss.log || true"),
        worker_vm.ssh("cat /tmp/worker.log || true")
    );
}
