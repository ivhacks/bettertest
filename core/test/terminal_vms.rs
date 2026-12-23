// Two qemu vms of bettertest's own: the boss in one, the worker in the other. Playwright opens
// the boss UI, clicks Terminal, and the command has to run on the worker vm. Cargo sets
// CARGO_BIN_EXE only for an integration test, which is why this file is one.

use std::{
    fs,
    io::Write,
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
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

struct HostWorker {
    child: Child,
    port: u16,
    key: String,
}

impl Drop for HostWorker {
    fn drop(&mut self) {
        // SIGTERM, so the worker stops its vms. SIGKILL would leave qemu running.
        let _ = Command::new("kill")
            .args(["-TERM", &self.child.id().to_string()])
            .status();
        let _ = self.child.wait();
    }
}

struct Tunnel(Child);

impl Drop for Tunnel {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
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

async fn start_host_worker() -> HostWorker {
    let port = free_port();
    let log = fs::File::create(format!(
        "/var/tmp/bettertest-terminal-host-worker-{port}.log"
    ))
    .unwrap();
    let child = Command::new(binary())
        .args([
            "worker",
            "--localhost",
            "--worker-port",
            &port.to_string(),
            "--tasks",
            "2",
        ])
        .stdout(Stdio::from(log.try_clone().unwrap()))
        .stderr(Stdio::from(log))
        .spawn()
        .unwrap();
    let key_path = format!("{WORK}/worker-key");
    let deadline = Instant::now() + Duration::from_secs(30);
    let key = loop {
        if let Ok(key) = fs::read_to_string(&key_path) {
            let key = key.trim().to_string();
            if !key.is_empty() {
                break key;
            }
        }
        assert!(
            Instant::now() < deadline,
            "host worker never wrote {key_path}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let url = format!("http://127.0.0.1:{port}/health");
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if reqwest::Client::new()
            .get(&url)
            .header("Authorization", format!("Bearer {key}"))
            .send()
            .await
            .is_ok_and(|r| r.status().is_success())
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "host worker never answered {url}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    HostWorker { child, port, key }
}

async fn start_vm(worker: &HostWorker) -> String {
    let reply = reqwest::Client::new()
        .post(format!("http://127.0.0.1:{}/start-vm", worker.port))
        .header("Authorization", format!("Bearer {}", worker.key))
        .json(&serde_json::json!({
            "image": DEBIAN,
            "arch": if cfg!(target_arch = "aarch64") {
                "aarch64"
            } else {
                "x86_64"
            },
        }))
        .send()
        .await
        .unwrap();
    let status = reply.status();
    let body = reply.text().await.unwrap_or_default();
    assert!(status.is_success(), "start-vm {status}: {body}");
    let started: serde_json::Value = serde_json::from_str(&body).unwrap();
    started["id"].as_str().unwrap().to_string()
}

fn vm_dir(id: &str) -> PathBuf {
    Path::new(WORK).join("vms").join(id)
}

fn tool(name: &str) -> PathBuf {
    let tools = Path::new(WORK).join("tools");
    let mut dirs: Vec<_> = fs::read_dir(&tools)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    let dir = dirs
        .last()
        .unwrap_or_else(|| panic!("no vm tools in {}", tools.display()));
    dir.join(name)
}

fn ssh_port(id: &str) -> u16 {
    let pid = fs::read_to_string(vm_dir(id).join("qemu.pid")).unwrap();
    let cmd = fs::read(format!("/proc/{}/cmdline", pid.trim())).unwrap();
    let cmd = String::from_utf8_lossy(&cmd).replace('\0', " ");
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

fn ssh_opts(id: &str) -> Vec<String> {
    let key = vm_dir(id).join("key");
    vec![
        "-F".into(),
        "/dev/null".into(),
        "-o".into(),
        "IdentitiesOnly=yes".into(),
        "-o".into(),
        "IdentityAgent=none".into(),
        "-o".into(),
        "StrictHostKeyChecking=no".into(),
        "-o".into(),
        "UserKnownHostsFile=/dev/null".into(),
        "-o".into(),
        "LogLevel=ERROR".into(),
        "-i".into(),
        key.to_str().unwrap().into(),
        "-o".into(),
        format!("Port={}", ssh_port(id)),
    ]
}

fn ssh(id: &str, script: &str) -> String {
    let out = Command::new(tool("ssh"))
        .arg("-n")
        .args(ssh_opts(id))
        .args(["bt@127.0.0.1", script])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "ssh {id} {script}: {}\n{}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn scp(id: &str, from: &Path, to: &str) {
    let mut args = ssh_opts(id);
    // scp takes -P, not -o Port=.
    if let Some(i) = args.iter().position(|a| a.starts_with("Port=")) {
        let port = args.remove(i);
        if i > 0 && args.get(i - 1).map(String::as_str) == Some("-o") {
            args.remove(i - 1);
        }
        args.push("-P".into());
        args.push(port.trim_start_matches("Port=").into());
    }
    let dest = format!("bt@127.0.0.1:{to}");
    // The carried scp looks for ssh at /usr/local/bin/ssh unless told otherwise.
    let out = Command::new(tool("scp"))
        .arg("-S")
        .arg(tool("ssh"))
        .args(&args)
        .arg("-r")
        .arg(from)
        .arg(&dest)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "scp {from:?} -> {id}:{to}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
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

fn lan_ip(id: &str) -> String {
    let addrs = ssh(id, "ip -4 -o addr show");
    addrs
        .split_whitespace()
        .find(|w| w.starts_with("10.42.0."))
        .map(|w| w.split('/').next().unwrap().to_string())
        .unwrap_or_else(|| panic!("vm {id} has no sibling LAN address:\n{addrs}"))
}

fn copy_bettertest(id: &str) {
    ssh(id, "mkdir -p /tmp/bt && chmod 777 /tmp/bt");
    scp(id, Path::new(binary()), "/tmp/bt/bettertest");
    ssh(id, "chmod 755 /tmp/bt/bettertest");
    // A debug boss reads the UI from the build directory whose path is compiled in.
    let ui = ui_dir();
    let parent = ui.parent().unwrap();
    ssh(
        id,
        &format!(
            "sudo mkdir -p {} && sudo chmod -R 777 {}",
            parent.display(),
            parent.display()
        ),
    );
    scp(id, &ui, &format!("{}/", parent.display()));
}

fn tunnel_boss(id: &str) -> (Tunnel, u16) {
    let local = free_port();
    let mut args = ssh_opts(id);
    args.extend([
        "-N".into(),
        "-L".into(),
        format!("127.0.0.1:{local}:127.0.0.1:7357"),
        "bt@127.0.0.1".into(),
    ]);
    let child = Command::new(tool("ssh"))
        .arg("-n")
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    (Tunnel(child), local)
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
    let host = start_host_worker().await;
    // One after the other: the first downloads the image, the second uses the cache.
    let boss_id = start_vm(&host).await;
    let worker_id = start_vm(&host).await;

    let boss_host = ssh(&boss_id, "hostname");
    let worker_host = ssh(&worker_id, "hostname");
    assert_ne!(
        boss_host, worker_host,
        "the two vms need distinct hostnames"
    );
    let worker_lan = lan_ip(&worker_id);
    let boss_lan = lan_ip(&boss_id);
    assert_ne!(worker_lan, boss_lan);
    let ping = ssh(
        &boss_id,
        &format!("ping -c 1 -W 5 {worker_lan} && echo ping-ok"),
    );
    assert!(
        ping.contains("ping-ok"),
        "boss vm cannot reach worker vm: {ping}"
    );

    copy_bettertest(&boss_id);
    copy_bettertest(&worker_id);

    ssh(
        &boss_id,
        "mkdir -p /tmp/pipedefs && setsid -f /tmp/bt/bettertest boss --boss-port 7357 --artifact-port 7359 /tmp/pipedefs </dev/null >/tmp/boss.log 2>&1",
    );
    ssh(
        &worker_id,
        "sudo useradd --create-home --shell /usr/sbin/nologin worker && \
         sudo mkdir -p /var/tmp/bettertest && sudo chown worker:worker /var/tmp/bettertest && \
         sudo cp /tmp/bt/bettertest /tmp/bt/bettertest-worker && \
         sudo chmod 755 /tmp/bt/bettertest-worker && \
         sudo runuser -u worker -- env SHELL=/usr/sbin/nologin \
           setsid -f /tmp/bt/bettertest-worker worker --worker-port 7358 \
           </dev/null >/tmp/worker.log 2>&1",
    );

    let (_tunnel, ui_port) = tunnel_boss(&boss_id);
    let boss = format!("http://127.0.0.1:{ui_port}");
    let tunnel_deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if std::net::TcpStream::connect(("127.0.0.1", ui_port)).is_ok() {
            break;
        }
        assert!(
            Instant::now() < tunnel_deadline,
            "ssh tunnel to the boss vm never opened on {ui_port}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if reqwest::get(format!("{boss}/api/pipelines"))
            .await
            .is_ok_and(|r| r.status().is_success())
        {
            break;
        }
        if Instant::now() >= deadline {
            let log = ssh(&boss_id, "cat /tmp/boss.log || true");
            panic!("boss vm never answered\n{log}");
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    let key_deadline = Instant::now() + Duration::from_secs(30);
    let worker_key = loop {
        let key = ssh(
            &worker_id,
            "sudo cat /var/tmp/bettertest/worker-key 2>/dev/null || true",
        );
        if !key.is_empty() {
            break key;
        }
        if Instant::now() >= key_deadline {
            let log = ssh(&worker_id, "cat /tmp/worker.log || true");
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

    let deadline = Instant::now() + Duration::from_secs(30);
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
            &boss,
            &worker_host,
            &boss_host,
        ])
        .status()
        .unwrap();
    assert!(
        status.success(),
        "the workers page terminal did not run on the worker vm ({status})\nboss:\n{}\nworker:\n{}",
        ssh(&boss_id, "cat /tmp/boss.log || true"),
        ssh(&worker_id, "cat /tmp/worker.log || true")
    );
}
