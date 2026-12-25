// Virtual machines, without root. qemu's user-mode networking needs no bridge, tap device or setuid
// helper: the vm reaches the worker at 10.0.2.2, and the worker reaches the vm's ssh through a port
// forwarded on 127.0.0.1. A second NIC joins every vm of this worker on one qemu socket multicast
// LAN, so sibling vms can reach each other. cloud-init inside the vm fetches its config from the
// worker and installs a unit that calls back every time the vm finishes booting, so nothing waits
// on a timer or retries ssh until it works.

use crate::{client, lock, text, tools, workdir, worker};
use bettertest_shared::Arch;
use rustix::process::Pid;
use std::{
    collections::HashMap,
    fs,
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

#[derive(Default)]
pub struct Vms {
    // Where this worker listens, so a vm can call back at 10.0.2.2.
    pub port: u16,
    // cloud-init may ask for its config (user-data, meta-data) on any boot, so it is served for the
    // vm's whole life.
    cloud_init: Mutex<HashMap<String, String>>,
    // The sibling-LAN address of each vm, as cloud-init's network-config.
    network_config: Mutex<HashMap<String, String>>,
    // Next host number on 10.42.0.0/24. 0 means none taken yet; the first vm gets .2.
    next_lan: Mutex<u8>,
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
            EMULATED_BOOT_TIMEOUT
        };
        let id = Uuid::new_v4().simple().to_string();
        // 0777 so the next unix user's worker can clean it up if this worker dies.
        let dir = workdir::dir("vms").map_err(text)?.join(&id);
        workdir::shared_dir(&dir).map_err(text)?;
        let unbooted = Unbooted {
            vms: self,
            id: &id,
            dir: &dir,
        };
        let vm = self.boot(&id, &dir, &base, qemu, timeout).await?;
        std::mem::forget(unbooted);
        lock(&self.running).insert(id.clone(), vm);
        Ok(id)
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
        // A cloud image is a disk just big enough for itself, about a gigabyte left over: a
        // package upgrade fills that. The guest's cloud-init grows its root into the room.
        worker::output(
            Command::new(tools::path("qemu-img")?)
                .args(["resize", "-q"])
                .arg(&disk)
                .arg("+16G"),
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
        let (user_mac, lan_mac, lan_ip) = self.take_lan();
        lock(&self.network_config)
            .insert(id.to_string(), network_config(&user_mac, &lan_mac, &lan_ip));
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
            .arg("-device")
            .arg(format!("virtio-net-pci,netdev=net,mac={user_mac}"))
            // Sibling vms of this worker share this LAN. localaddr keeps the multicast on the host.
            .arg("-netdev")
            .arg(format!(
                "socket,id=lan,mcast=230.0.0.1:{},localaddr=127.0.0.1",
                self.mcast_port()
            ))
            .arg("-device")
            .arg(format!("virtio-net-pci,netdev=lan,mac={lan_mac}"))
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
        let found =
            (lock(&self.running).get(id)).map(|vm| (vm.dir.join("console.log"), vm.boot_timeout));
        let (console, timeout) = found.ok_or_else(|| format!("no vm {id}"))?;
        let booted = self.wait_for_boot(id);
        // --no-block returns once systemd has queued the reboot. Without it, systemctl waits out
        // the shutdown and the ssh session dies with the guest. Dropping that wait kills ssh,
        // and a signal on that session can cancel the reboot before it happens.
        let reboot = self.as_root(id, "systemctl reboot --no-block", "").await;
        // Only the vm calling from its next boot says it rebooted. A shutdown can end the session
        // before sshd sends the exit status (Fedora's often does): ssh exits 255 mid-reboot.
        let ssh = reboot.err().unwrap_or_default();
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
        self.forget(id);
        let _ = vm.qemu.kill().await;
        fs::remove_dir_all(&vm.dir).map_err(text)
    }

    /// Drops vm `id`'s cloud-init config and whoever waits for it to boot, which ends that wait.
    fn forget(&self, id: &str) {
        lock(&self.cloud_init).remove(id);
        lock(&self.network_config).remove(id);
        lock(&self.waiting).remove(id);
    }

    /// MACs of the user-mode NIC and the sibling NIC, and the sibling IPv4 address, unique among
    /// this worker's vms.
    fn take_lan(&self) -> (String, String, String) {
        let mut next = lock(&self.next_lan);
        if *next < 2 {
            *next = 2;
        }
        let n = *next;
        *next = n.saturating_add(1);
        (
            format!("52:54:42:00:01:{n:02x}"),
            format!("52:54:42:00:00:{n:02x}"),
            format!("10.42.0.{n}"),
        )
    }

    /// UDP port of the sibling LAN. The worker's own port, so two workers on one machine do not
    /// share a LAN. Tests that pass port 0 still get a usable multicast port.
    fn mcast_port(&self) -> u16 {
        if self.port == 0 { 3758 } else { self.port }
    }

    /// Runs `script` as root in vm `id`, with `input` on its stdin.
    pub async fn as_root(&self, id: &str, script: &str, input: &str) -> Result<(), String> {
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
            // A write fails only when ssh has ended without reading it all, whose exit says why.
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(input.as_bytes()).await;
            }
            let out = child.wait_with_output().await.map_err(text)?;
            if !out.status.success() {
                let stderr = String::from_utf8_lossy(&out.stderr);
                return Err(format!("ssh {}: {stderr}", out.status));
            }
            Ok(())
        };
        let limit = Duration::from_secs(60);
        let ran = tokio::time::timeout(limit, ran).await;
        ran.unwrap_or_else(|_| Err(format!("ssh did not return within {limit:?}")))
    }

    /// What ssh and scp are given to log in to vm `id` as `bt`, at its port on 127.0.0.1, a task's
    /// run() and copy() too. They ignore ~/.ssh/config, agents and known_hosts: the vm is brand
    /// new and only our key works.
    pub fn ssh(&self, id: &str) -> Option<String> {
        let running = lock(&self.running);
        let vm = running.get(id)?;
        Some(format!(
            "-F /dev/null -o IdentitiesOnly=yes -o IdentityAgent=none -o StrictHostKeyChecking=no \
             -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -i {} -o Port={}",
            vm.dir.join("key").display(),
            vm.ssh_port
        ))
    }

    pub fn cloud_init(&self, id: &str, file: &str) -> Option<String> {
        let user_data = lock(&self.cloud_init).get(id)?.clone();
        match file {
            "user-data" => Some(user_data),
            "meta-data" => Some(format!(
                "instance-id: {id}\nlocal-hostname: {}\n",
                hostname(id)
            )),
            "network-config" => lock(&self.network_config).get(id).cloned(),
            _ => None,
        }
    }

    /// The vm finished booting. Returns false when nobody is waiting for it.
    pub fn ready(&self, id: &str) -> bool {
        let waiting = lock(&self.waiting).remove(id);
        waiting.is_some_and(|ready| ready.send(()).is_ok())
    }
}

/// Removes what a vm that did not boot left: its config, whoever waits for it, and its directory,
/// disk included. A boot that failed drops it, and so does a caller hanging up (a boss restarting,
/// say), which drops `start` midway.
struct Unbooted<'a> {
    vms: &'a Vms,
    id: &'a str,
    dir: &'a Path,
}

impl Drop for Unbooted<'_> {
    fn drop(&mut self) {
        self.vms.forget(self.id);
        let _ = fs::remove_dir_all(self.dir);
    }
}

/// This worker's own architecture, which kvm runs at full speed.
#[cfg(target_arch = "aarch64")]
pub const NATIVE: Arch = Arch::Aarch64;
#[cfg(not(target_arch = "aarch64"))]
pub const NATIVE: Arch = Arch::X86_64;

/// Each vm's hostname, unique so a terminal on one is not mistaken for a terminal on another.
fn hostname(id: &str) -> String {
    let short: String = id.chars().take(12).collect();
    format!("bt-{short}")
}

/// cloud-init replaces the guest's network when it is given a network-config, so the user-mode
/// NIC keeps DHCP here too: ssh and the ready callback use it. The sibling NIC gets a static
/// address and no gateway, so the default route stays on the user-mode NIC.
fn network_config(user_mac: &str, lan_mac: &str, ip: &str) -> String {
    format!(
        "version: 2
ethernets:
  user:
    match:
      macaddress: \"{user_mac}\"
    dhcp4: true
  sibling:
    match:
      macaddress: \"{lan_mac}\"
    addresses:
      - {ip}/24
"
    )
}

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
    let images = workdir::dir("vm-images").map_err(text)?;
    let path = images.join(format!("{}.qcow2", worker::cache_key(url)));
    if path.exists() {
        return Ok(path);
    }

    let response = client::check(url, reqwest::get(url).await).await?;
    // A half-written image is never mistaken for a cached one.
    client::save(response, &path)
        .await
        .map_err(|e| format!("could not download {url}: {e}"))?;
    Ok(path)
}

/// Deletes what downloads and unpacks killed midway left in `dir`: dot entries. None takes an
/// hour, so another worker's live one stays.
pub fn remove_stale_temps(dir: &str) {
    let entries = workdir::dir(dir).and_then(fs::read_dir);
    for entry in entries.into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let modified = entry.metadata().and_then(|meta| meta.modified()).ok();
        let stale = modified.and_then(|time| time.elapsed().ok()) > Some(Duration::from_secs(3600));
        if stale && name.starts_with('.') {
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
        let pid = fs::read_to_string(dir.join("qemu.pid")).ok();
        if let Some(pid) = pid.and_then(|pid| Pid::from_raw(pid.trim().parse().ok()?)) {
            let cmdline = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
            if String::from_utf8_lossy(&cmdline).contains(&*dir.to_string_lossy()) {
                worker::gone(pid).await;
            }
        }
        println!("removing leftover vm {}", dir.display());
        fs::remove_dir_all(&dir)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "../test/vm.rs"]
mod tests;
