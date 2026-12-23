// Tests of vm.rs, a child module of it (see the #[path] at its end), so they
// reach what it keeps private.

use super::{Vm, Vms, console_excerpt, remove_stale_temps, user_data};
use crate::lock;
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::process::CommandExt,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, SystemTime},
};

#[test]
fn console_excerpt_keeps_the_failure_under_apparmor_spam() {
    let mut text = String::from("Timed out waiting for device dev-disk-by-partuuid-efi.device\n");
    text.push_str("Dependency failed for boot-efi.mount - /boot/efi.\n");
    text.push_str("local-fs.target: Triggering OnFailure= dependencies.\n");
    text.push_str("You are in emergency mode.\n");
    for i in 0..50 {
        text.push_str(&format!(
            "[  {i}.0] audit: apparmor=\"STATUS\" operation=\"profile_load\" name=\"p{i}\"\n"
        ));
    }
    let excerpt = console_excerpt(&text);
    assert!(excerpt.contains("boot-efi.mount"));
    assert!(excerpt.contains("emergency mode"));
    assert!(!excerpt.contains("profile_load"));
}

/// A worker killed during a download leaves its partial file beside the image. Once it is old,
/// the next vm start deletes it; a fresh one may be another worker's download under way, and the
/// image stays.
#[test]
fn stale_temporary_files_beside_images_are_removed() {
    let dir = &crate::workdir::dir("vm-stale-test").unwrap();
    let _ = fs::remove_dir_all(dir);
    fs::create_dir_all(dir).unwrap();
    let image = dir.join("image.qcow2");
    let id = uuid::Uuid::new_v4().simple();
    let old = SystemTime::now() - Duration::from_secs(2 * 3600);
    let file = |path: &Path, modified: SystemTime| {
        fs::File::create(path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
    };
    // A download's partial file, as client::save names it.
    file(&crate::workdir::sibling(&image, &id.to_string()), old);
    file(&image, old);
    let fresh = image.with_file_name(format!(".{}.partial", uuid::Uuid::new_v4().simple()));
    file(&fresh, SystemTime::now() - Duration::from_secs(600));
    remove_stale_temps("vm-stale-test");
    let mut left: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    left.sort();
    let mut expected = vec![fresh, image];
    expected.sort();
    assert_eq!(left, expected);
    let _ = fs::remove_dir_all(dir);
}

/// A worker killed while writing out its tools leaves a half-written `.<uuid>` directory in
/// tools/. Once it is old, the next vm start deletes it, files and all. A fresh one may be another
/// worker's unpack under way and stays, as do the tools themselves.
#[test]
fn stale_tool_unpacks_are_removed() {
    let unpacked = crate::tools::path("").unwrap();
    let tools = unpacked.parent().unwrap();
    // Named as tools::unpack names its partial directory, and partly filled the same way.
    let partial = || {
        let dir = tools.join(format!(".{}", uuid::Uuid::new_v4().simple()));
        fs::create_dir(&dir).unwrap();
        fs::copy(unpacked.join("ssh"), dir.join("ssh")).unwrap();
        dir
    };
    let stale = partial();
    let old = SystemTime::now() - Duration::from_secs(2 * 3600);
    fs::File::open(&stale).unwrap().set_modified(old).unwrap();
    let fresh = partial();
    let ten_minutes = SystemTime::now() - Duration::from_secs(600);
    fs::File::open(&fresh)
        .unwrap()
        .set_modified(ten_minutes)
        .unwrap();
    remove_stale_temps("tools");
    assert!(!stale.exists(), "{}", stale.display());
    assert!(fresh.join("ssh").exists(), "{}", fresh.display());
    assert!(unpacked.join("ssh").exists());
    fs::remove_dir_all(fresh).unwrap();
}

/// A container's sshd standing in for a vm, its key in `dir`: (the container, `docker run`, sshd's
/// port). Its `sudo` kills bt's sessions, as a reboot does, then calls back on `callback_port`.
fn sshd(dir: &Path, callback_port: u16) -> (Container, std::process::Child, u16) {
    crate::tests::require_docker();
    let image = "bettertest-test-sshd";
    let mut build = Command::new("docker")
        .args(["buildx", "build", "--load", "--quiet", "--tag", image, "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let dockerfile = b"FROM debian:trixie\n\
        RUN apt-get update && apt-get install -y --no-install-recommends openssh-server procps \
        && useradd --create-home bt\n\
        RUN printf '#!/bin/bash\\npkill --signal KILL --uid bt sshd\\n\
        : > /dev/tcp/127.0.0.1/$(cat /callback)\\n' > /usr/local/bin/sudo \
        && chmod 755 /usr/local/bin/sudo\n";
    build.stdin.take().unwrap().write_all(dockerfile).unwrap();
    assert!(build.wait().unwrap().success(), "could not build {image}");

    let _ = fs::remove_dir_all(dir);
    fs::create_dir_all(dir).unwrap();
    let keygen = Command::new(tool("ssh-keygen"))
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(dir.join("key"))
        .status()
        .unwrap();
    assert!(keygen.success());
    let public_key = fs::read_to_string(dir.join("key.pub")).unwrap();
    let ssh_port = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .unwrap()
        .port();
    let name = format!("bettertest-test-sshd-{}", uuid::Uuid::new_v4().simple());
    let container = Container(name.clone());
    let setup = format!(
        "echo {callback_port} > /callback && mkdir /home/bt/.ssh \
         && echo '{}' > /home/bt/.ssh/authorized_keys && chown -R bt /home/bt/.ssh \
         && exec /usr/sbin/sshd -D -e -p {ssh_port}",
        public_key.trim()
    );
    let mut sshd = Command::new("docker")
        .args(["run", "--rm", "--name", &name, "--network", "host", image])
        .args(["sh", "-c", &setup])
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut log = BufReader::new(sshd.stderr.take().unwrap()).lines();
    // sshd says so once it listens. The rest of its log is read too, so docker never writes to a
    // closed pipe.
    let listening = log.any(|line| line.unwrap().contains("Server listening"));
    assert!(listening, "sshd did not start");
    std::thread::spawn(move || log.for_each(drop));

    (container, sshd, ssh_port)
}

/// Vms holding one vm, "vm", that is `sshd`'s container; its qemu only a sleep.
fn sshd_vm(dir: &Path, ssh_port: u16) -> Vms {
    let vms = Vms::new(0);
    let qemu = tokio::process::Command::new("sleep")
        .arg("600")
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let boot_timeout = Duration::from_secs(2);
    let vm = Vm {
        qemu,
        dir: dir.to_path_buf(),
        ssh_port,
        boot_timeout,
    };
    lock(&vms.running).insert("vm".to_string(), vm);
    vms
}

/// A command run() started in a vm dies with its task, as in a container: a task that times out
/// (its process group killed, ssh with it) would otherwise leave it holding the vm's CPU. What a
/// command started in the background on purpose and finished stays for the next run().
#[tokio::test]
async fn a_hung_command_in_a_vm_dies_with_its_task() {
    let dir = &crate::workdir::dir("vm-hang-test").unwrap();
    let (container, mut sshd, ssh_port) = sshd(dir, 0);
    let vms = sshd_vm(dir, ssh_port);
    let target = serde_json::json!({
        "kind": "vm", "ssh": tool("ssh"), "scp": tool("scp"), "options": vms.ssh("vm").unwrap(),
    });
    let task = |commands: &[&str]| {
        Command::new("python3")
            .arg("-c")
            .arg(
                "import json, sys, types\n\
                 bettertest = types.ModuleType('bettertest')\n\
                 exec(sys.argv[1], bettertest.__dict__)\n\
                 bettertest._target = json.loads(sys.argv[2])\n\
                 for command in sys.argv[3:]:\n    bettertest.run(command)\n",
            )
            .arg(crate::pipedef::LIBRARY)
            .arg(target.to_string())
            .args(commands)
            .process_group(0)
            .stdout(Stdio::null())
            .spawn()
            .unwrap()
    };
    let mut hangs = task(&[
        "sleep 600 > /dev/null 2>&1 & echo $! > /tmp/server",
        "sleep 700 & echo $! > /tmp/hung; wait",
    ]);
    let ssh = |command: &str| {
        let options = vms.ssh("vm").unwrap();
        let output = Command::new(tool("ssh"))
            .args(options.split_whitespace())
            .args(["bt@127.0.0.1", command])
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    let hung = ssh("until [ -s /tmp/hung ]; do sleep 0.1; done; cat /tmp/server /tmp/hung");
    let [server, hung] = hung.split_whitespace().collect::<Vec<_>>()[..] else {
        panic!("{hung:?}")
    };
    // As a worker ends a task: SIGKILL to its process group.
    let kill = format!("kill -KILL -{}", hangs.id());
    let killed = Command::new("sh").args(["-c", &kill]).status().unwrap();
    assert!(killed.success());
    hangs.wait().unwrap();
    let left = ssh(&format!(
        "for i in $(seq 100); do [ -d /proc/{hung} ] || break; sleep 0.1; done; \
         ls -d /proc/{server} /proc/{hung} 2>/dev/null"
    ));
    assert_eq!(left, format!("/proc/{server}\n"));
    vms.delete("vm").await.unwrap();
    drop(container);
    sshd.wait().unwrap();
}

/// A guest's shutdown can end the ssh session before sshd sends the exit status of `systemctl
/// reboot`: ssh exits 255, "closed by remote host", though the reboot is under way. A container's
/// sshd stands in for the vm, with a `sudo` that ends the session that way, then calls back as the
/// next boot's bettertest-ready would.
#[tokio::test]
async fn a_reboot_that_drops_the_ssh_session_counts_once_the_vm_is_back() {
    let dir = &crate::workdir::dir("vm-reboot-test").unwrap();
    let callback = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let callback_port = callback.local_addr().unwrap().port();
    let (container, mut sshd, ssh_port) = sshd(dir, callback_port);

    let vms = sshd_vm(dir, ssh_port);

    // Nothing calls back: ssh's failure says why. Killed, sshd closes the session or resets the
    // connection, as the race goes; either way ssh's words are in the error.
    let err = vms.reboot("vm").await.unwrap_err();
    let said = err
        .strip_prefix("vm vm did not come back within 2s\nssh exit status: 255: ")
        .and_then(|rest| rest.strip_suffix("\nlast lines of the vm console:\n"));
    let closed = [
        "Connection to 127.0.0.1 closed by remote host.",
        "Read from remote host 127.0.0.1: Connection reset by peer",
    ];
    assert!(
        said.is_some_and(|said| closed.iter().any(|c| said.starts_with(c))),
        "{err:?}"
    );
    callback.accept().await.unwrap();

    let (rebooted, ready) = tokio::join!(vms.reboot("vm"), async {
        callback.accept().await.unwrap();
        vms.ready("vm")
    });
    assert_eq!(rebooted, Ok(()));
    assert!(ready);

    // Deleting the vm removes its directory too.
    vms.delete("vm").await.unwrap();
    assert!(!dir.exists());
    drop(container);
    sshd.wait().unwrap();
}

/// Removes the container when the test ends, failed or not. Left running, it would keep the
/// attached docker client alive, and with it the test lock that client inherited.
struct Container(String);

impl Drop for Container {
    fn drop(&mut self) {
        let _ = Command::new("docker")
            .args(["rm", "--force", &self.0])
            .output();
    }
}

/// One of the tools this binary carries, as the worker runs it.
fn tool(name: &str) -> std::path::PathBuf {
    crate::tools::path(name).unwrap()
}

/// A vm that never calls back, at an ssh port where nothing listens, so `reboot` asks in vain and
/// can only finish once it gives up or something else ends its wait.
fn silent_vm(vms: &Vms, name: &str) -> std::path::PathBuf {
    // Not under vm-reboot-test, which the test above empties whenever it starts.
    let dir = crate::workdir::dir(&format!("vm-silent-{name}")).unwrap();
    let qemu = tokio::process::Command::new("sleep")
        .arg("600")
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let ssh_port = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .unwrap()
        .port();
    let boot_timeout = Duration::from_secs(5);
    let vm = Vm {
        qemu,
        dir: dir.clone(),
        ssh_port,
        boot_timeout,
    };
    lock(&vms.running).insert(name.to_string(), vm);
    dir
}

/// A vm deleted mid-reboot never boots again, so the reboot fails, at once.
#[tokio::test]
async fn a_reboot_fails_when_its_vm_is_deleted_meanwhile() {
    let vms = Vms::new(0);
    silent_vm(&vms, "gone");
    let (rebooted, deleted) = tokio::join!(vms.reboot("gone"), vms.delete("gone"));
    assert_eq!(deleted, Ok(()));
    let why = "vm gone was deleted or rebooted again";
    assert_eq!(rebooted, Err(why.into()));
}

/// Two tasks of a parallel stage rebooting one vm: neither may say it is back before it is.
#[tokio::test]
async fn overlapping_reboots_never_say_the_vm_is_back_before_it_is() {
    let vms = Vms::new(0);
    let dir = silent_vm(&vms, "twice");
    let (first, second) = tokio::join!(vms.reboot("twice"), vms.reboot("twice"));
    let why = "vm twice was deleted or rebooted again";
    assert_eq!(first, Err(why.into()));
    assert!(
        second
            .unwrap_err()
            .starts_with("vm twice did not come back within 5s")
    );
    vms.delete("twice").await.unwrap();
    assert!(!dir.exists());
}

/// cloud-init asks the worker for a vm's user-data and meta-data, on every boot: they are served
/// for as long as the vm lives, nothing else is, and nothing of a deleted vm is.
#[tokio::test]
async fn a_vm_s_cloud_init_config_lives_as_long_as_the_vm() {
    let vms = Vms::new(7358);
    let dir = silent_vm(&vms, "configured");
    let host = "http://10.0.2.2:7358/vm/configured";
    let config = user_data("ssh-ed25519 AAAA bt", host);
    lock(&vms.cloud_init).insert("configured".into(), config);

    let user = vms.cloud_init("configured", "user-data").unwrap();
    assert!(user.starts_with("#cloud-config\n"), "{user}");
    assert!(user.contains("      - ssh-ed25519 AAAA bt\n"), "{user}");
    // The unit that says the vm booted calls back where this worker serves the vm.
    let ready = format!("r.Request('{host}/ready', method='POST')");
    assert!(user.contains(&ready), "{user}");
    let meta = vms.cloud_init("configured", "meta-data");
    let meta_data = "instance-id: configured\nlocal-hostname: bt-configured\n";
    assert_eq!(meta.as_deref(), Some(meta_data));
    // This fake vm never took a sibling-LAN address.
    assert_eq!(vms.cloud_init("configured", "network-config"), None);
    assert_eq!(vms.cloud_init("configured", "vendor-data"), None);
    assert_eq!(vms.cloud_init("configured", "../key"), None);
    assert_eq!(vms.cloud_init("unknown", "user-data"), None);
    let options = vms.ssh("configured").unwrap();
    let key = format!(" -i {} -o Port=", dir.join("key").display());
    assert!(options.contains(&key), "{options}");

    vms.delete("configured").await.unwrap();
    assert_eq!(vms.cloud_init("configured", "user-data"), None);
    assert_eq!(vms.ssh("configured"), None);
    assert!(!dir.exists());
}

/// A vm says it booted once per boot, to whoever waits for that boot. Saying it with nobody
/// waiting (a boot nobody asked for, or a vm the worker does not know) is answered 404.
#[tokio::test]
async fn a_boot_call_back_reaches_only_whoever_waits_for_it() {
    let vms = Vms::new(0);
    assert!(!vms.ready("nobody"));
    let booted = vms.wait_for_boot("booting");
    assert!(vms.ready("booting"));
    assert_eq!(booted.await, Ok(()));
    assert!(!vms.ready("booting"), "that boot was already reported");

    assert_eq!(vms.delete("unknown").await, Err("no vm unknown".into()));
    assert_eq!(vms.reboot("unknown").await, Err("no vm unknown".into()));
}

/// ssh that ends before it has read what it was to pass on (a vm whose sshd is gone) says why:
/// writing to it fails too, but a broken pipe says nothing of the vm. A file of secrets bigger
/// than the pipe holds is the case where that write fails every time.
#[tokio::test]
async fn ssh_that_cannot_reach_its_vm_says_why_whatever_it_was_given() {
    let vms = Vms::new(0);
    let dir = silent_vm(&vms, "unreachable");
    let input = "x".repeat(1 << 20);
    let why = vms.as_root("unreachable", "cat", &input).await.unwrap_err();
    assert!(why.starts_with("ssh exit status: 255: "), "{why}");
    assert!(why.contains("Connection refused"), "{why}");
    vms.delete("unreachable").await.unwrap();
    assert!(!dir.exists());
}

/// A caller that hangs up while its vm boots (a boss restarting, say) drops `start` midway: the
/// vm's directory, its disk and its cloud-init config go with it, as they do when a boot fails.
#[tokio::test]
async fn a_vm_whose_caller_hangs_up_while_it_boots_leaves_nothing() {
    let url = "http://bettertest.invalid/hangs-up.qcow2";
    let images = crate::workdir::dir("vm-images").unwrap();
    let base = images.join(format!("{}.qcow2", crate::worker::cache_key(url)));
    let created = ["create", "-q", "-f", "qcow2", &base.to_string_lossy(), "1M"];
    assert!(
        Command::new(tool("qemu-img"))
            .args(created)
            .status()
            .unwrap()
            .success()
    );
    let vms = Vms::new(0);
    let id = {
        let start = vms.start(url, None);
        tokio::pin!(start);
        loop {
            if let Some(id) = lock(&vms.cloud_init).keys().next().cloned() {
                break id;
            }
            tokio::select! {
                started = &mut start => panic!("a vm with an empty disk booted: {started:?}"),
                () = tokio::time::sleep(Duration::from_millis(50)) => {}
            }
        }
    };
    let dir = crate::workdir::dir("vms").unwrap().join(&id);
    assert!(!dir.exists(), "{} is still there", dir.display());
    assert!(lock(&vms.cloud_init).is_empty());
    assert!(lock(&vms.waiting).is_empty());
    fs::remove_file(base).unwrap();
}

/// Distro configuration for real cloud-VM worker update-and-reboot tests.
struct UpdateDistro {
    name: &'static str,
    image_url: &'static str,
    arch: bettertest_shared::Arch,
    /// Shell snippet run after reboot (with BEFORE_TS and BEFORE_LOG_LINES exported) that exits 0
    /// iff the distro's package manager actually ran an upgrade.
    verify_pkg_log: &'static str,
    /// Shell snippet to count baseline log lines before /update.
    baseline_log_lines: &'static str,
}

fn find_bettertest_bin(arch: bettertest_shared::Arch) -> std::path::PathBuf {
    let env_key = format!("BETTERTEST_VM_BIN_{}", arch.as_str().to_ascii_uppercase());
    if let Ok(path) = std::env::var(&env_key) {
        let p = std::path::PathBuf::from(path);
        assert!(p.is_file(), "{env_key}={} does not exist", p.display());
        return p;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let musl = root.join(format!(
        "target/{}-unknown-linux-musl/release/bettertest",
        arch.as_str()
    ));
    if musl.is_file() {
        return musl;
    }
    if arch == super::NATIVE {
        for rel in ["target/release/bettertest", "target/debug/bettertest"] {
            let p = root.join(rel);
            if p.is_file() {
                return p;
            }
        }
    }
    panic!(
        "no bettertest binary found for {} (checked {env_key} and {})",
        arch.as_str(),
        musl.display()
    );
}

async fn vm_ssh(
    vms: &Vms,
    id: &str,
    cmd: &str,
    limit: Duration,
) -> Result<(i32, String, String), String> {
    let options = vms.ssh(id).ok_or_else(|| format!("no vm {id}"))?;
    let mut ssh = tokio::process::Command::new(crate::tools::path("ssh")?);
    ssh.args(options.split_whitespace())
        .args(["bt@127.0.0.1", cmd])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let out = tokio::time::timeout(limit, ssh.output())
        .await
        .map_err(|_| format!("ssh timed out after {limit:?}: {cmd}"))?
        .map_err(crate::text)?;
    Ok((
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

async fn vm_scp(vms: &Vms, id: &str, local: &Path, remote: &str) -> Result<(), String> {
    let options = vms.ssh(id).ok_or_else(|| format!("no vm {id}"))?;
    let mut scp = tokio::process::Command::new(crate::tools::path("scp")?);
    scp.arg("-S")
        .arg(crate::tools::path("ssh")?)
        .args(options.split_whitespace())
        .arg(local)
        .arg(format!("bt@127.0.0.1:{remote}"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(120), scp.output())
        .await
        .map_err(|_| format!("scp timed out: {}", local.display()))?
        .map_err(crate::text)?;
    if !out.status.success() {
        return Err(format!(
            "scp {} failed: {}",
            local.display(),
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(())
}

async fn verify_worker_update_and_reboot(distro: UpdateDistro) {
    use axum::{Router, extract::Path as AxumPath, http::StatusCode, routing::get, routing::post};
    use std::sync::Arc;

    let bin_path = find_bettertest_bin(distro.arch);
    let bin_bytes = fs::read(&bin_path).unwrap();
    // Append a harmless trailing comment to the ELF binary so the updated binary has a distinct
    // sha256 while remaining a valid executable.
    let mut new_bytes = bin_bytes.clone();
    new_bytes.extend_from_slice(b"\n#bettertest-vm-update-test\n");
    let new_sha = crate::auth::hex(&openssl::sha::sha256(&new_bytes));
    let scratch = crate::workdir::dir(&format!("vm-upd-{}", uuid::Uuid::new_v4())).unwrap();
    let new_bin_path = scratch.join("bettertest.new");
    fs::write(&new_bin_path, &new_bytes).unwrap();

    // Serve cloud-init user-data/meta-data and the /ready boot callback for Vms.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let vms = Arc::new(Vms::new(port));
    let vms_ci = vms.clone();
    let vms_ready = vms.clone();
    let app = Router::new()
        .route(
            "/vm/{id}/{file}",
            get(move |AxumPath((id, file)): AxumPath<(String, String)>| {
                let vms = vms_ci.clone();
                async move {
                    match vms.cloud_init(&id, &file) {
                        Some(body) => (StatusCode::OK, body),
                        None => (StatusCode::NOT_FOUND, String::new()),
                    }
                }
            }),
        )
        .route(
            "/vm/{id}/ready",
            post(move |AxumPath(id): AxumPath<String>| {
                let vms = vms_ready.clone();
                async move {
                    vms.ready(&id);
                    StatusCode::OK
                }
            }),
        );
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let id = vms
        .start(distro.image_url, Some(distro.arch))
        .await
        .unwrap_or_else(|e| panic!("[{}] vm start failed: {e}", distro.name));

    let result: Result<(), String> = async {
        // Install bettertest worker binary & systemd service inside the VM.
        vm_scp(&vms, &id, &bin_path, "/tmp/bettertest").await?;
        vm_scp(&vms, &id, &new_bin_path, "/var/tmp/bettertest.new").await?;

        let setup = r#"set -ex
sudo install -m 755 /tmp/bettertest /usr/local/bin/bettertest
sudo chown bt:bt /usr/local/bin /usr/local/bin/bettertest
command -v restorecon >/dev/null 2>&1 && sudo restorecon /usr/local/bin/bettertest || true
sudo tee /etc/systemd/system/bettertest-worker.service >/dev/null <<'UNIT'
[Unit]
Description=bettertest worker
After=network-online.target
Wants=network-online.target

[Service]
User=bt
ExecStart=/usr/local/bin/bettertest worker --worker-port 7358 --localhost
Restart=on-failure

[Install]
WantedBy=multi-user.target
UNIT
sudo systemctl daemon-reload
sudo systemctl enable --now bettertest-worker
for _ in $(seq 1 60); do
  if [ -f /var/tmp/bettertest/worker-key ] && curl -sf -H "Authorization: Bearer $(cat /var/tmp/bettertest/worker-key)" http://127.0.0.1:7358/health >/dev/null; then
    exit 0
  fi
  sleep 1
done
echo "worker did not become ready" >&2
sudo journalctl -u bettertest-worker --no-pager -n 40 >&2
exit 1
"#;
        let (code, out, err) = vm_ssh(&vms, &id, setup, Duration::from_secs(180)).await?;
        if code != 0 {
            return Err(format!("setup failed ({code}): {out}{err}"));
        }

        // Record boot_id and package-log baseline before triggering /update.
        let (code, boot_before, err) = vm_ssh(
            &vms,
            &id,
            "cat /proc/sys/kernel/random/boot_id",
            Duration::from_secs(30),
        )
        .await?;
        if code != 0 {
            return Err(format!("read boot_id before failed: {err}"));
        }
        let boot_before = boot_before.trim().to_string();

        let (_, before_ts, _) =
            vm_ssh(&vms, &id, "date +%s", Duration::from_secs(30)).await?;
        let before_ts = before_ts.trim().to_string();

        let (_, baseline_lines, _) =
            vm_ssh(&vms, &id, distro.baseline_log_lines, Duration::from_secs(30)).await?;
        let baseline_lines = baseline_lines.trim().to_string();

        // Register the next-boot callback BEFORE triggering /update so a dropped SSH session
        // (exit 255) during reboot can never race or cause a false failure.
        let rebooted = vms.wait_for_boot(&id);

        let header = crate::client::SHA256_HEADER;
        let update_cmd = [
            "KEY=$(cat /var/tmp/bettertest/worker-key)",
            &format!(
                "RESP=$(curl -sS -w '\\n%{{http_code}}' -X POST -H \"Authorization: Bearer $KEY\" -H \"{header}: {new_sha}\" --data-binary @/var/tmp/bettertest.new http://127.0.0.1:7358/update)"
            ),
            "CODE=$(printf '%s' \"$RESP\" | tail -n1)",
            "echo \"$RESP\"",
            "test \"$CODE\" = 200",
        ]
        .join(" && ");
        let update_limit = if distro.arch == super::NATIVE {
            Duration::from_secs(1200)
        } else {
            Duration::from_secs(1800)
        };
        let (code, out, err) = vm_ssh(&vms, &id, &update_cmd, update_limit).await?;
        // Exit 255 means sshd closed as the guest began rebooting right after answering.
        if code != 0 && code != 255 {
            return Err(format!("/update failed (ssh exit {code}): {out}{err}"));
        }

        // Wait for bettertest-ready.service from the NEW boot.
        let boot_timeout = if distro.arch == super::NATIVE {
            super::NATIVE_BOOT_TIMEOUT
        } else {
            super::EMULATED_BOOT_TIMEOUT
        };
        tokio::time::timeout(boot_timeout, rebooted)
            .await
            .map_err(|_| format!("vm did not come back after reboot within {boot_timeout:?}"))?
            .map_err(|_| "boot wait channel closed".to_string())?;

        // Verify boot_id changed, new binary is installed, worker is active, and pkg update ran.
        let (code, boot_after, err) = vm_ssh(
            &vms,
            &id,
            "cat /proc/sys/kernel/random/boot_id",
            Duration::from_secs(60),
        )
        .await?;
        if code != 0 {
            return Err(format!("read boot_id after reboot failed: {err}"));
        }
        let boot_after = boot_after.trim().to_string();
        if boot_after == boot_before {
            return Err(format!(
                "boot_id did not change ({boot_before}); machine did not reboot"
            ));
        }

        let verify_worker = [
            "set -ex",
            "for _ in $(seq 1 30); do systemctl is-active bettertest-worker && break; sleep 1; done",
            "systemctl is-active bettertest-worker",
            "GOT=$(sha256sum /usr/local/bin/bettertest | awk '{print $1}')",
            &format!("test \"$GOT\" = \"{new_sha}\""),
            "curl -sf -H \"Authorization: Bearer $(cat /var/tmp/bettertest/worker-key)\" http://127.0.0.1:7358/health >/dev/null",
        ]
        .join("\n");
        let (code, out, err) = vm_ssh(&vms, &id, &verify_worker, Duration::from_secs(90)).await?;
        if code != 0 {
            return Err(format!("post-reboot worker check failed: {out}{err}"));
        }

        let verify_pkg = format!(
            "BEFORE_TS={before_ts} BEFORE_LOG_LINES={baseline_lines} sh -ex -c '{}'",
            distro.verify_pkg_log
        );
        let (code, out, err) = vm_ssh(&vms, &id, &verify_pkg, Duration::from_secs(60)).await?;
        if code != 0 {
            return Err(format!("package update verification failed: {out}{err}"));
        }

        println!(
            "[{}] update+reboot passed: boot_id {} -> {}, binary updated, package upgrade verified",
            distro.name,
            &boot_before[..8],
            &boot_after[..8],
        );
        Ok(())
    }
    .await;

    let _ = vms.delete(&id).await;
    server.abort();
    let _ = fs::remove_dir_all(&scratch);
    if let Err(e) = result {
        panic!("[{}] {e}", distro.name);
    }
}

/// Real Fedora cloud VM: worker /update runs dnf update, replaces binary, reboots, and comes back.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "boots a real cloud VM and runs OS package updates"]
async fn fedora_update_and_reboot() {
    let image_url = if cfg!(target_arch = "aarch64") {
        "https://download.fedoraproject.org/pub/fedora/linux/releases/44/Cloud/aarch64/images/Fedora-Cloud-Base-Generic-44-1.7.aarch64.qcow2"
    } else {
        "https://download.fedoraproject.org/pub/fedora/linux/releases/44/Cloud/x86_64/images/Fedora-Cloud-Base-Generic-44-1.7.x86_64.qcow2"
    };
    verify_worker_update_and_reboot(UpdateDistro {
        name: "fedora",
        image_url,
        arch: super::NATIVE,
        baseline_log_lines: "wc -l /var/log/dnf5.log /var/log/dnf.log 2>/dev/null | tail -n1 | awk '{print $1+0}'",
        verify_pkg_log: r#"LOG=$(ls /var/log/dnf5.log /var/log/dnf.log 2>/dev/null | head -n1); test -n "$LOG"; tail -n +$((BEFORE_LOG_LINES + 1)) "$LOG" | grep -qiE "update|upgrade""#,
    })
    .await;
}

/// Real Ubuntu cloud VM: worker /update runs apt-get update && apt-get upgrade, replaces binary,
/// reboots, and comes back.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "boots a real cloud VM and runs OS package updates"]
async fn ubuntu_update_and_reboot() {
    let image_url = if cfg!(target_arch = "aarch64") {
        "https://cloud-images.ubuntu.com/noble/current/noble-server-cloudimg-arm64.img"
    } else {
        "https://cloud-images.ubuntu.com/noble/current/noble-server-cloudimg-amd64.img"
    };
    verify_worker_update_and_reboot(UpdateDistro {
        name: "ubuntu",
        image_url,
        arch: super::NATIVE,
        baseline_log_lines: "wc -l /var/log/apt/history.log 2>/dev/null | awk '{print $1+0}'",
        verify_pkg_log: r#"if [ -f /var/log/apt/history.log ] && tail -n +$((BEFORE_LOG_LINES + 1)) /var/log/apt/history.log | grep -q "apt-get upgrade"; then exit 0; fi; test $(stat -c %Y /var/cache/apt/pkgcache.bin) -ge $BEFORE_TS"#,
    })
    .await;
}

/// Real Arch Linux cloud VM (upstream official Arch cloudimg - the least edgy Arch-based distro:
/// standard systemd + pacman + cloud-init without derivative quirks): worker /update runs
/// pacman -Syu --noconfirm, replaces binary, reboots, and comes back.
#[cfg(target_arch = "x86_64")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "boots a real cloud VM and runs OS package updates; needs an x86_64 worker"]
async fn arch_update_and_reboot() {
    verify_worker_update_and_reboot(UpdateDistro {
        name: "arch",
        image_url: "https://geo.mirror.pkgbuild.com/images/latest/Arch-Linux-x86_64-cloudimg.qcow2",
        arch: super::NATIVE,
        baseline_log_lines: "wc -l /var/log/pacman.log 2>/dev/null | awk '{print $1+0}'",
        verify_pkg_log: r#"tail -n +$((BEFORE_LOG_LINES + 1)) /var/log/pacman.log | grep -q "starting full system upgrade""#,
    })
    .await;
}
