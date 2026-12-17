// Virtual machines, without root. qemu's user-mode networking needs no bridge, tap device or setuid
// helper: the vm reaches the worker at 10.0.2.2, and the worker reaches the vm's ssh through a port
// forwarded on 127.0.0.1. cloud-init inside the vm fetches its config from the worker and installs a
// unit that calls back every time the vm finishes booting, so nothing waits on a timer or retries
// ssh until it works.

use crate::{
    client, lock, text, tools,
    workdir::{self, RemoveOnDrop, sibling},
    worker,
};
use bettertest_shared::Arch;
use std::{
    collections::HashMap,
    fs,
    io::Read,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Mutex,
    time::Duration,
};
use tokio::{
    io::AsyncWriteExt,
    process::{Child, Command},
    sync::oneshot,
    time::sleep,
};
use uuid::Uuid;

// kvm. An emulated guest is a different wait: its clock runs at wall speed while the cpu does not.
const NATIVE_BOOT_TIMEOUT: Duration = Duration::from_secs(300);
const EMULATED_BOOT_TIMEOUT: Duration = Duration::from_secs(1800);
const MARKER: &str = "emulated-cmdline";

// Debian cloud requires /boot/efi from local-fs.target, and that target's failure is emergency
// mode. sulogin then stops, because the image's root account is locked, so cloud-init never runs.
// The wait for the EFI partition is systemd's device timeout, 90s. On a small host, TCG still has
// not created the by-partuuid link by then (a fast machine does it in well under 90s). The start
// timeout covers units such as udev that are on the same clock. Both are kernel command line
// options, so they apply before that mount is attempted.
const EMULATED_KERNEL_ARGS: &str =
    "systemd.default_device_timeout_sec=900 systemd.default_timeout_start_sec=900";

#[derive(Default)]
pub struct Vms {
    // Where this worker listens, so a vm can call back at 10.0.2.2.
    pub port: u16,
    // cloud-init may ask for its config (user-data, meta-data) on any boot, so it is served for the
    // vm's whole life.
    cloud_init: Mutex<HashMap<String, String>>,
    // Who is waiting for a vm to finish booting, the first time or after a reboot.
    waiting: Mutex<HashMap<String, oneshot::Sender<()>>>,
    running: Mutex<HashMap<String, Vm>>,
}

struct Vm {
    qemu: Child,
    dir: PathBuf,
    ssh_port: u16,
    boot_timeout: Duration,
}

impl Vms {
    pub fn new(port: u16) -> Self {
        Self {
            port,
            ..Self::default()
        }
    }

    /// Boots a vm from the qcow2 image at `image_url` and waits until it is ready for ssh. `arch`
    /// is the image's architecture, this worker's own when None.
    pub async fn start(&self, image_url: &str, arch: Option<Arch>) -> Result<String, String> {
        let arch = arch.unwrap_or(NATIVE);
        // qemu for a vm of `arch`, with the machine it needs. Its firmware is among the tools.
        let mut qemu = Command::new(tools::path(&format!("qemu-system-{}", arch.as_str()))?);
        if arch == Arch::Aarch64 {
            // virt is qemu's machine made for vms; arm boots a disk image through UEFI. With
            // highmem=off everything sits below 4 GiB, which an M1's kvm can map.
            qemu.args(["-M", "virt,gic-version=max,highmem=off", "-bios"])
                .arg(tools::path("edk2-aarch64-code.fd")?);
        }
        qemu.arg("-L").arg(tools::path("")?);
        let base = cached_image(image_url).await?;
        let timeout = if arch == NATIVE {
            NATIVE_BOOT_TIMEOUT
        } else {
            // The guest reads this off its disk, before systemd starts the mount that would fail.
            let image = base.clone();
            tokio::task::spawn_blocking(move || ensure_emulated_cmdline(&image))
                .await
                .map_err(|_| "could not prepare the emulated vm image".to_string())??;
            EMULATED_BOOT_TIMEOUT
        };
        let id = Uuid::new_v4().simple().to_string();
        // 0777 so the next unix user's worker can clean it up if this worker dies.
        let dir = workdir::dir("vms").map_err(text)?.join(&id);
        workdir::shared_dir(&dir).map_err(text)?;
        match self.boot(&id, &dir, &base, qemu, timeout).await {
            Ok(vm) => {
                lock(&self.running).insert(id.clone(), vm);
                Ok(id)
            }
            Err(e) => {
                lock(&self.cloud_init).remove(&id);
                lock(&self.waiting).remove(&id);
                let _ = fs::remove_dir_all(&dir);
                Err(e)
            }
        }
    }

    async fn boot(
        &self,
        id: &str,
        dir: &Path,
        base: &Path,
        mut qemu: Command,
        timeout: Duration,
    ) -> Result<Vm, String> {
        let key = dir.join("key");
        worker::output(
            Command::new(tools::path("ssh-keygen")?)
                .args(["-q", "-t", "ed25519", "-N", "", "-f"])
                .arg(&key),
            None,
        )
        .await?;
        let public_key = fs::read_to_string(dir.join("key.pub")).map_err(text)?;

        let disk = dir.join("disk.qcow2");
        // A copy-on-write overlay: the vm writes here, the shared base image never changes.
        worker::output(
            Command::new(tools::path("qemu-img")?)
                .args(["create", "-q", "-f", "qcow2", "-F", "qcow2", "-b"])
                .arg(base)
                .arg(&disk),
            None,
        )
        .await?;

        let ssh_port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|listener| listener.local_addr())
            .map_err(text)?
            .port();
        let host = format!("http://10.0.2.2:{}/vm/{id}", self.port);
        let config = user_data(public_key.trim(), &host);
        lock(&self.cloud_init).insert(id.to_string(), config);
        let booted = self.wait_for_boot(id);

        let console = dir.join("console.log");
        let qemu_log = dir.join("qemu.log");
        let stderr = fs::File::create(&qemu_log).map_err(text)?;
        let program = qemu.as_std().get_program().to_string_lossy().into_owned();
        let mut qemu = qemu
            // kvm when this user may use /dev/kvm and the vm is this machine's architecture,
            // otherwise plain emulation. Slow, but it boots.
            .args([
                "-accel", "kvm", "-accel", "tcg", "-cpu", "max", "-m", "2048", "-smp", "2",
            ])
            .args(["-display", "none", "-serial"])
            .arg(format!("file:{}", console.display()))
            .arg("-drive")
            .arg(format!("file={},if=virtio", disk.display()))
            .arg("-netdev")
            .arg(format!("user,id=net,hostfwd=tcp:127.0.0.1:{ssh_port}-:22"))
            .args(["-device", "virtio-net-pci,netdev=net"])
            // TCG has no hardware rng. cloud-init and sshd wait on /dev/random without this.
            .args(["-device", "virtio-rng-pci"])
            // Tells cloud-init to fetch user-data and meta-data from the worker.
            .arg("-smbios")
            .arg(format!("type=1,serial=ds=nocloud-net;s={host}/"))
            .arg("-pidfile")
            .arg(dir.join("qemu.pid"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(stderr)
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("could not start {program}: {e}"))?;

        tokio::select! {
            _ = booted => Ok(Vm { qemu, dir: dir.to_path_buf(), ssh_port, boot_timeout: timeout }),
            _ = qemu.wait() => {
                let stderr = fs::read_to_string(&qemu_log).unwrap_or_default();
                Err(format!("qemu exited while booting: {stderr}{}", console_tail(&console)))
            }
            _ = sleep(timeout) => {
                Err(format!("vm did not finish booting within {timeout:?}{}", console_tail(&console)))
            }
        }
    }

    /// Reboots the vm cleanly and waits until it has finished booting again.
    pub async fn reboot(&self, id: &str) -> Result<(), String> {
        let found = (lock(&self.running).get(id))
            .map(|vm| (ssh_options(vm), vm.dir.join("console.log"), vm.boot_timeout));
        let (options, console, timeout) = found.ok_or_else(|| format!("no vm {id}"))?;
        let booted = self.wait_for_boot(id);
        // --no-block returns once systemd has queued the reboot. Without it, systemctl waits out
        // the shutdown and the ssh session dies with the guest. Dropping that wait kills ssh,
        // and a signal on that session can cancel the reboot before it happens.
        let reboot = Command::new(tools::path("ssh")?)
            .args(options.split_whitespace())
            .args(["bt@127.0.0.1", "sudo systemctl reboot --no-block"])
            .stdin(Stdio::null())
            .output();
        // Only the vm calling from its next boot says it rebooted. A shutdown can end the session
        // before sshd sends the exit status (Fedora's often does): ssh exits 255 mid-reboot.
        let ssh = match tokio::time::timeout(Duration::from_secs(60), reboot).await {
            Ok(Ok(out)) => format!(
                "ssh {}\n{}",
                out.status,
                String::from_utf8_lossy(&out.stderr)
            ),
            Ok(Err(e)) => format!("could not run ssh: {e}"),
            Err(_) => "ssh did not return within 60s".into(),
        };
        tokio::select! {
            r = booted => r.map_err(|_| format!("vm {id} was deleted or rebooted again")),
            _ = sleep(timeout) => {
                let console = console_tail(&console);
                Err(format!("vm {id} did not come back within {timeout:?}\n{}{console}", ssh.trim()))
            }
        }
    }

    fn wait_for_boot(&self, id: &str) -> oneshot::Receiver<()> {
        let (ready, booted) = oneshot::channel();
        lock(&self.waiting).insert(id.to_string(), ready);
        booted
    }

    pub async fn delete(&self, id: &str) -> Result<(), String> {
        let Some(mut vm) = lock(&self.running).remove(id) else {
            return Err(format!("no vm {id}"));
        };
        lock(&self.cloud_init).remove(id);
        lock(&self.waiting).remove(id);
        let _ = vm.qemu.kill().await;
        fs::remove_dir_all(&vm.dir).map_err(text)
    }

    /// Writes a task's secrets (`yaml`) into vm `id`, as /run/secrets/bettertest.yaml: root's, and
    /// read-only for everyone else, in /run, which does not outlive the vm's next boot.
    pub async fn put_secrets(&self, id: &str, yaml: &str) -> Result<(), String> {
        let script = "mkdir -p /run/secrets && rm -f /run/secrets/bettertest.yaml && umask 0222 \
                      && cat > /run/secrets/bettertest.yaml";
        self.as_root(id, script, yaml).await
    }

    pub async fn remove_secrets(&self, id: &str) -> Result<(), String> {
        self.as_root(id, "rm -f /run/secrets/bettertest.yaml", "")
            .await
    }

    /// Runs `script` as root in vm `id`, with `input` on its stdin.
    async fn as_root(&self, id: &str, script: &str, input: &str) -> Result<(), String> {
        let options = self.ssh(id).ok_or_else(|| format!("no vm {id}"))?;
        let mut ssh = Command::new(tools::path("ssh")?);
        ssh.args(options.split_whitespace())
            .args(["bt@127.0.0.1", &format!("sudo sh -c '{script}'")])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let ran = async {
            let mut child = ssh.spawn().map_err(|e| format!("could not run ssh: {e}"))?;
            if let Some(mut stdin) = child.stdin.take() {
                stdin.write_all(input.as_bytes()).await.map_err(text)?;
            }
            let out = child.wait_with_output().await.map_err(text)?;
            match out.status.success() {
                true => Ok(()),
                false => Err(format!(
                    "ssh {}: {}",
                    out.status,
                    String::from_utf8_lossy(&out.stderr)
                )),
            }
        };
        let limit = Duration::from_secs(60);
        let ran = tokio::time::timeout(limit, ran).await;
        ran.unwrap_or_else(|_| Err(format!("ssh did not return within {limit:?}")))
    }

    /// What ssh and scp are given to log in to vm `id` as `bt`, at its port on 127.0.0.1.
    pub fn ssh(&self, id: &str) -> Option<String> {
        lock(&self.running).get(id).map(ssh_options)
    }

    pub fn cloud_init(&self, id: &str, file: &str) -> Option<String> {
        let user_data = lock(&self.cloud_init).get(id)?.clone();
        match file {
            "user-data" => Some(user_data),
            "meta-data" => Some(format!(
                "instance-id: {id}\nlocal-hostname: bettertest-vm\n"
            )),
            _ => None,
        }
    }

    /// The vm finished booting. Returns false when nobody is waiting for it.
    pub fn ready(&self, id: &str) -> bool {
        let waiting = lock(&self.waiting).remove(id);
        waiting.is_some_and(|ready| ready.send(()).is_ok())
    }
}

/// This worker's own architecture, which kvm runs at full speed.
#[cfg(target_arch = "aarch64")]
pub const NATIVE: Arch = Arch::Aarch64;
#[cfg(not(target_arch = "aarch64"))]
pub const NATIVE: Arch = Arch::X86_64;

fn user_data(public_key: &str, host: &str) -> String {
    // bettertest-ready runs at the end of every boot, after sshd is up, and tells the worker. On the
    // first boot, runcmd starts sshd before enabling it. Debian's ssh.service also answers to
    // sshd.service, the name everywhere else; python3 is there because cloud-init itself needs it.
    format!(
        "#cloud-config
users:
  - name: bt
    sudo: ALL=(ALL) NOPASSWD:ALL
    shell: /bin/bash
    ssh_authorized_keys:
      - {public_key}
write_files:
  - path: /etc/systemd/system/bettertest-ready.service
    content: |
      [Unit]
      Description=Tell the bettertest worker this vm has booted
      Wants=network-online.target
      After=network-online.target ssh.service sshd.service

      [Service]
      Type=oneshot
      ExecStart=/usr/bin/python3 -c \"import urllib.request as r; r.urlopen(r.Request('{host}/ready', method='POST'))\"

      [Install]
      WantedBy=multi-user.target
runcmd:
  - [systemctl, start, sshd]
  - [systemctl, enable, --now, bettertest-ready.service]
"
    )
}

/// What ssh and scp are given to reach `vm`, a task's run() and copy() too. They ignore
/// ~/.ssh/config, agents and known_hosts: the vm is brand new and only our key works.
fn ssh_options(vm: &Vm) -> String {
    format!(
        "-F /dev/null -o IdentitiesOnly=yes -o IdentityAgent=none -o StrictHostKeyChecking=no \
         -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -i {} -o Port={}",
        vm.dir.join("key").display(),
        vm.ssh_port
    )
}

fn console_tail(console: &Path) -> String {
    let excerpt = console_excerpt(&fs::read_to_string(console).unwrap_or_default());
    format!("\nlast lines of the vm console:\n{excerpt}")
}

/// AppArmor logs one line per profile. On a slow boot those lines are the whole tail, and the
/// line that says why the boot stopped is gone.
fn console_excerpt(text: &str) -> String {
    let lines: Vec<&str> = text
        .lines()
        .filter(|line| !(line.contains("apparmor=\"STATUS\"") && line.contains("profile_load")))
        .collect();
    let start = lines.len().saturating_sub(40);
    lines[start..].join("\n")
}

/// Downloads the image at `url` the first time it is asked for. The copy is keyed by that URL, so
/// a later change at the same URL is not fetched again.
async fn cached_image(url: &str) -> Result<PathBuf, String> {
    remove_stale_temps("vm-images");
    remove_stale_temps("tools");
    let images = workdir::dir("vm-images").map_err(text)?;
    let path = images.join(format!("{}.qcow2", worker::cache_key(url)));
    if path.exists() {
        return Ok(path);
    }

    let response = client::check(url, reqwest::get(url).await).await?;
    // A half-written image is never mistaken for a cached one.
    client::save(response, url, &path)
        .await
        .map_err(|e| format!("could not download {url}: {e}"))?;
    Ok(path)
}

/// Deletes what downloads, rewrites and unpacks killed midway left in `dir`: dot entries, but for
/// the marker. None takes an hour, so another worker's live one stays.
fn remove_stale_temps(dir: &str) {
    let entries = workdir::dir(dir).and_then(fs::read_dir);
    for entry in entries.into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let modified = entry.metadata().and_then(|meta| meta.modified()).ok();
        let stale = modified.and_then(|time| time.elapsed().ok()) > Some(Duration::from_secs(3600));
        if stale && name.starts_with('.') && !name.ends_with(MARKER) {
            let _ = fs::remove_file(entry.path()).or_else(|_| fs::remove_dir_all(entry.path()));
        }
    }
}

/// Stops vms and deletes vm directories left behind by a worker process that died.
pub async fn remove_leftovers() -> std::io::Result<()> {
    for entry in fs::read_dir(workdir::dir("vms")?)? {
        let dir = entry?.path();
        // Only kill the pid if it is still that qemu. After a reboot the number may belong to
        // something else entirely.
        if let Ok(pid) = fs::read_to_string(dir.join("qemu.pid")) {
            let pid = pid.trim();
            let cmdline = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
            if String::from_utf8_lossy(&cmdline).contains(&*dir.to_string_lossy())
                && let Ok(pid) = pid.parse()
            {
                worker::gone(pid).await;
            }
        }
        println!("removing leftover vm {}", dir.display());
        fs::remove_dir_all(&dir)?;
    }
    Ok(())
}

/// A marker from a worker that linked grub.cfg over itself. debugfs `ln` does not keep the link
/// count, so removing the temporary name deletes the inode while the directory entry stays. The
/// first boot still reads the old blocks. The guest then reuses that inode (its journal directory)
/// and the next boot stops at `grub>` with `can't find command ''`.
fn cmdline_stamp() -> String {
    format!("v2\n{EMULATED_KERNEL_ARGS}\n")
}

/// Puts `EMULATED_KERNEL_ARGS` on the image's kernel command line, once. Overlays created after
/// this see it. Boots in any worker may rewrite it at once, each in files of its own.
fn ensure_emulated_cmdline(image: &Path) -> Result<(), String> {
    let marker = sibling(image, MARKER);
    let modified = |path: &Path| fs::metadata(path).and_then(|meta| meta.modified()).ok();
    let stamped = fs::read_to_string(&marker).ok() == Some(cmdline_stamp());
    if stamped && modified(&marker) >= modified(image) {
        return Ok(());
    }
    let id = Uuid::new_v4().simple();
    let temp = |suffix| RemoveOnDrop(sibling(image, &format!("{id}.{suffix}")));
    let (raw, rewritten, grub_file) = (temp("raw"), temp("qcow2"), temp("grub.cfg"));
    let convert = |from: &str, to: &str, input: &Path, output: &Path| {
        let (input, output) = (input.to_string_lossy(), output.to_string_lossy());
        let args = ["convert", "-f", from, "-O", to, &input, &output];
        tool("qemu-img", &args)
    };
    convert("qcow2", "raw", image, &raw.0)?;
    // The partition table is in the first MiB.
    let mut prefix = vec![];
    let read = fs::File::open(&raw.0).and_then(|file| file.take(1 << 20).read_to_end(&mut prefix));
    read.map_err(text)?;
    let offset = largest_partition_offset(&prefix)?;
    let spec = format!("{}?offset={offset}", raw.0.display());
    // Debian's grub.cfg and Fedora's grub2 one. The edit is on a raw copy; the cached qcow is
    // replaced only after e2fsck accepts it, so a crash mid-edit leaves the previous image.
    let Some((cfg_path, grub)) = find_grub(&spec)? else {
        return write_marker(&marker);
    };
    // Always write a new inode. An image whose text is already right can still have grub.cfg
    // pointing at a deleted inode, and skipping the write would stamp that image as done.
    let updated = extend_linux_cmdline(&grub)?;
    fs::write(&grub_file.0, &updated).map_err(text)?;
    // The old name goes first, then the file is written as a new inode. debugfs `ln` does not keep
    // a link count, and writing a second name while the old entry still points at a deleted inode
    // makes debugfs reuse that inode and the entry stays deleted. Reading the file cannot tell: a
    // deleted inode still returns its old bytes.
    let _ = debugfs(&["-w", "-R", &format!("rm {cfg_path}"), &spec]);
    let write = format!("write {} {cfg_path}", grub_file.0.display());
    debugfs(&["-w", "-R", &write, &spec])?;
    tool("e2fsck", &["-fn", &spec])
        .map_err(|e| format!("rewritten vm image is not a consistent filesystem: {e}"))?;
    convert("raw", "qcow2", &raw.0, &rewritten.0)?;
    replace(&rewritten.0, image)?;
    write_marker(&marker)
}

fn write_marker(marker: &Path) -> Result<(), String> {
    let new = RemoveOnDrop(marker.with_extension(Uuid::new_v4().simple().to_string()));
    fs::write(&new.0, cmdline_stamp()).map_err(text)?;
    replace(&new.0, marker)
}

/// Another user's file can be replaced, not written; 0666 whatever the umask, so anyone can next.
fn replace(new: &Path, path: &Path) -> Result<(), String> {
    fs::set_permissions(new, fs::Permissions::from_mode(0o666)).map_err(text)?;
    fs::rename(new, path).map_err(text)
}

/// Byte offset of the largest GPT partition. A cloud image's root filesystem is that partition;
/// the EFI one is much smaller.
fn largest_partition_offset(disk: &[u8]) -> Result<u64, String> {
    if disk.get(512..520) != Some(b"EFI PART".as_slice()) {
        return Err("vm image has no GPT, so its boot timeout cannot be set".to_string());
    }
    let entry_lba = u64::from_le_bytes(le(disk, 512 + 72)?);
    let nent = u32::from_le_bytes(le(disk, 512 + 80)?);
    let entsz = u32::from_le_bytes(le(disk, 512 + 84)?);
    if nent > 128 || !(128..=512).contains(&entsz) {
        return Err("vm image has a GPT this worker will not parse".to_string());
    }
    let start = entry_lba.saturating_mul(512);
    let end = start.saturating_add(u64::from(nent) * u64::from(entsz));
    let table = (disk.get(start as usize..end as usize))
        .ok_or("vm image partition table is past the start of the disk")?;
    let mut best: Option<(u64, u64)> = None;
    for entry in table.chunks_exact(entsz as usize) {
        let first = u64::from_le_bytes(le(entry, 32)?);
        let last = u64::from_le_bytes(le(entry, 40)?);
        let used = entry.iter().take(16).any(|b| *b != 0);
        if used && last >= first && best.is_none_or(|(_, got)| last - first + 1 > got) {
            best = Some((first, last - first + 1));
        }
    }
    let (first, _) = best.ok_or("vm image GPT has no partitions")?;
    Ok(first.saturating_mul(512))
}

/// The `N` bytes at `at`, for from_le_bytes.
fn le<const N: usize>(bytes: &[u8], at: usize) -> Result<[u8; N], String> {
    let slice = bytes.get(at..at + N).and_then(|s| s.try_into().ok());
    slice.ok_or_else(|| "truncated partition table".to_string())
}

/// Runs `program` to its end. Ok is its stdout and stderr; Err says what went wrong.
fn tool(program: &str, args: &[&str]) -> Result<(String, String), String> {
    let output = std::process::Command::new(tools::path(program)?)
        .args(args)
        .output()
        .map_err(|e| format!("could not run {program}: {e}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    if output.status.success() {
        Ok((stdout, stderr))
    } else {
        Err(format!("{program} failed: {stderr}{stdout}"))
    }
}

/// Runs debugfs. Ok is what it printed. It fails some requests with exit status 0, saying so only
/// in what it prints.
fn debugfs(args: &[&str]) -> Result<String, String> {
    let (stdout, stderr) = tool("debugfs", args)?;
    for needle in [
        "Filesystem not open",
        "Bad magic",
        "Ext2 file already exists",
        "invalid option",
        "File not found",
    ] {
        if stdout.contains(needle) || stderr.contains(needle) {
            return Err(format!("debugfs failed: {stderr}{stdout}"));
        }
    }
    Ok(stdout)
}

/// `(path, contents)` of the image's grub.cfg. None when it has none to edit.
fn find_grub(spec: &str) -> Result<Option<(String, String)>, String> {
    for path in ["/boot/grub/grub.cfg", "/boot/grub2/grub.cfg"] {
        match debugfs(&["-R", &format!("cat {path}"), spec]) {
            Ok(text) => return Ok(Some((path.to_string(), text))),
            Err(e) if e.contains("File not found") => {}
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}

/// Adds `EMULATED_KERNEL_ARGS` to every grub `linux` / `linuxefi` command. Existing copies of
/// these timeouts are replaced, so a later change of the values does not stack.
fn extend_linux_cmdline(cfg: &str) -> Result<String, String> {
    let mut changed = false;
    let mut out = String::new();
    for line in cfg.split_inclusive('\n') {
        let trimmed = line.trim_start();
        let command = trimmed.split_once([' ', '\t']).map(|(command, _)| command);
        if !matches!(command, Some("linux" | "linuxefi")) {
            out.push_str(line);
            continue;
        }
        let indent = line.strip_suffix(trimmed).unwrap_or_default();
        let kept: Vec<&str> = (trimmed.split_whitespace())
            .filter(|word| {
                !word.starts_with("systemd.default_device_timeout_sec=")
                    && !word.starts_with("systemd.default_timeout_start_sec=")
            })
            .collect();
        let newline = if line.ends_with('\n') { "\n" } else { "" };
        out += &format!("{indent}{} {EMULATED_KERNEL_ARGS}{newline}", kept.join(" "));
        changed = true;
    }
    changed.then_some(out).ok_or_else(|| {
        "grub.cfg has no linux command, so the emulated boot timeout cannot be set".to_string()
    })
}

#[cfg(test)]
#[path = "../test/vm.rs"]
mod tests;
