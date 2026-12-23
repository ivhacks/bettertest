// Tests of vm.rs, a child module of it (see the #[path] at its end), so they
// reach what it keeps private.

use super::{
    EMULATED_KERNEL_ARGS, MARKER, Vm, Vms, cmdline_stamp, console_excerpt, debugfs,
    ensure_emulated_cmdline, extend_linux_cmdline, find_grub, largest_partition_offset,
    remove_stale_temps, sibling, tool as run_tool, user_data, write_marker,
};
use crate::lock;
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::{
        fs::{MetadataExt, PermissionsExt},
        process::CommandExt,
    },
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant, SystemTime},
};

#[test]
fn linux_command_gains_the_emulated_timeout_once() {
    let cfg = "\
menuentry 'Debian GNU/Linux' {\n\
\tlinux\t/boot/vmlinuz root=PARTUUID=abc ro  \n\
\tinitrd\t/boot/initrd.img\n\
}\n\
menuentry 'recovery' {\n\
\tlinuxefi /boot/vmlinuz root=PARTUUID=abc ro single\n\
}\n";
    let once = extend_linux_cmdline(cfg).unwrap();
    let extended = format!(
        "\
menuentry 'Debian GNU/Linux' {{\n\
\tlinux /boot/vmlinuz root=PARTUUID=abc ro {EMULATED_KERNEL_ARGS}\n\
\tinitrd\t/boot/initrd.img\n\
}}\n\
menuentry 'recovery' {{\n\
\tlinuxefi /boot/vmlinuz root=PARTUUID=abc ro single {EMULATED_KERNEL_ARGS}\n\
}}\n"
    );
    assert_eq!(once, extended);
    // A last line without a newline keeps going without one.
    let last = extend_linux_cmdline("  linux /vmlinuz").unwrap();
    assert_eq!(last, format!("  linux /vmlinuz {EMULATED_KERNEL_ARGS}"));
    let twice = extend_linux_cmdline(&once).unwrap();
    assert_eq!(once, twice);
    let err = extend_linux_cmdline("set default=0\n").unwrap_err();
    assert!(err.contains("no linux command"), "{err}");
}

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

#[test]
fn largest_partition_is_the_root_not_the_efi_one() {
    let disk = gpt(&[(2048, 262143), (262144, 6289407)]);
    let offset = largest_partition_offset(&disk).unwrap();
    assert_eq!(offset, 262144 * 512);
    let err = largest_partition_offset(&[0; 2048]).unwrap_err();
    assert!(err.contains("no GPT"), "{err}");
    // Of two the same size, the first. Unused entries and backwards ones are no partitions.
    let offset = largest_partition_offset(&gpt(&[(10, 19), (30, 39)])).unwrap();
    assert_eq!(offset, 10 * 512);
    for parts in [&[][..], &[(100, 50)]] {
        let err = largest_partition_offset(&gpt(parts)).unwrap_err();
        assert_eq!(err, "vm image GPT has no partitions");
    }
    // A table of no entries has none either.
    let mut empty = gpt(&[(10, 19)]);
    empty[512 + 80..512 + 84].copy_from_slice(&0u32.to_le_bytes());
    let err = largest_partition_offset(&empty).unwrap_err();
    assert_eq!(err, "vm image GPT has no partitions");
    let mut far = gpt(&[(10, 19)]);
    far[512 + 72..512 + 80].copy_from_slice(&1000u64.to_le_bytes());
    let err = largest_partition_offset(&far).unwrap_err();
    assert_eq!(
        err,
        "vm image partition table is past the start of the disk"
    );
    // Where the table would be overflows a u64: past the disk, not a panic.
    far[512 + 72..512 + 80].copy_from_slice(&u64::MAX.to_le_bytes());
    let err = largest_partition_offset(&far).unwrap_err();
    assert_eq!(
        err,
        "vm image partition table is past the start of the disk"
    );
    // So does the partition's own offset. Whatever it saturates to, debugfs finds no filesystem.
    let huge = gpt(&[(u64::MAX - 10, u64::MAX)]);
    assert_eq!(largest_partition_offset(&huge).unwrap(), u64::MAX);
    // A partition of every sector a u64 counts is larger than any other, not one that overflows
    // (a panic in a debug build, a size of 0 in a release one).
    let whole = gpt(&[(10, 19), (0, u64::MAX)]);
    assert_eq!(largest_partition_offset(&whole).unwrap(), 0);
}

/// debugfs rewrite of a real grub.cfg inside a qcow2, the same path a worker takes.
#[test]
fn emulated_cmdline_is_written_into_the_image() {
    let dir = &crate::workdir::dir("vm-cmdline-test").unwrap();
    let _ = fs::remove_dir_all(dir);
    fs::create_dir_all(dir).unwrap();
    let qcow = corrupt_grub_image(dir);
    ensure_emulated_cmdline(&qcow).unwrap();
    let patched = dir.join("patched.raw");
    assert!(
        Command::new(tool("qemu-img"))
            .args([
                "convert",
                "-f",
                "qcow2",
                "-O",
                "raw",
                &qcow.to_string_lossy(),
                &patched.to_string_lossy(),
            ])
            .status()
            .unwrap()
            .success()
    );
    let spec = format!("{}?offset={}", patched.display(), 2048 * 512);
    let read = Command::new(tool("debugfs"))
        .args(["-R", "cat /boot/grub/grub.cfg", &spec])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&read.stdout);
    assert!(
        text.contains(EMULATED_KERNEL_ARGS),
        "stdout {}\nstderr {}",
        text,
        String::from_utf8_lossy(&read.stderr)
    );
    // A new file must not be handed grub.cfg's inode. That is what made reboot stop at grub>.
    let extra = dir.join("extra.txt");
    fs::write(&extra, "not grub\n").unwrap();
    let wrote = Command::new(tool("debugfs"))
        .args([
            "-w",
            "-R",
            &format!("write {} /extra.txt", extra.display()),
            &spec,
        ])
        .output()
        .unwrap();
    assert!(
        wrote.status.success(),
        "{}",
        String::from_utf8_lossy(&wrote.stderr)
    );
    let check = Command::new(tool("e2fsck"))
        .args(["-fn", &spec])
        .output()
        .unwrap();
    assert!(
        check.status.success(),
        "stdout {}\nstderr {}",
        String::from_utf8_lossy(&check.stdout),
        String::from_utf8_lossy(&check.stderr)
    );
    let read = Command::new(tool("debugfs"))
        .args(["-R", "cat /boot/grub/grub.cfg", &spec])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&read.stdout);
    assert!(text.contains(EMULATED_KERNEL_ARGS), "{text}");
    // The marker makes a second boot skip the rewrite.
    let before = fs::metadata(&qcow).unwrap().modified().unwrap();
    ensure_emulated_cmdline(&qcow).unwrap();
    assert_eq!(fs::metadata(&qcow).unwrap().modified().unwrap(), before);
    let _ = fs::remove_dir_all(dir);
}

/// An empty 32 MiB ext4 filesystem, `root.img` in `dir`.
fn ext4(dir: &Path) -> std::path::PathBuf {
    let root = dir.join("root.img");
    // mkfs.ext4 only makes the fixture, so it runs in a container: the tests need nothing from the
    // machine but docker. As the directory's owner, so the file is this test's to read.
    crate::tests::require_docker();
    let image = "bettertest-test-mkfs";
    let mut build = Command::new("docker")
        .args(["buildx", "build", "--load", "--quiet", "--tag", image, "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let dockerfile = b"FROM debian:trixie\n\
        RUN apt-get update && apt-get install -y --no-install-recommends e2fsprogs\n";
    build.stdin.take().unwrap().write_all(dockerfile).unwrap();
    assert!(build.wait().unwrap().success(), "could not build {image}");
    let owner = fs::metadata(dir).unwrap();
    let user = format!("{}:{}", owner.uid(), owner.gid());
    let mount = format!("{0}:{0}:z", dir.display());
    let root_path = root.display().to_string();
    let mkfs = Command::new("docker")
        .args(["run", "--rm", "--user", &user, "--volume", &mount, image])
        .args(["mkfs.ext4", "-q", "-F", "-L", "rootfs", &root_path, "32M"])
        .output()
        .unwrap();
    assert!(
        mkfs.status.success(),
        "{}",
        String::from_utf8_lossy(&mkfs.stderr)
    );
    root
}

/// Fedora keeps grub.cfg in /boot/grub2. debugfs says a file is not found on stderr, so a missing
/// /boot/grub/grub.cfg once read as an empty one, and that image failed for having no linux line.
#[test]
fn grub_cfg_is_found_where_the_image_keeps_it() {
    let dir = &crate::workdir::dir("vm-grub2-test").unwrap();
    let _ = fs::remove_dir_all(dir);
    fs::create_dir_all(dir).unwrap();
    let spec = ext4(dir).display().to_string();
    assert_eq!(find_grub(&spec).unwrap(), None);
    let grub = dir.join("grub.cfg");
    fs::write(&grub, "linux /vmlinuz ro\n").unwrap();
    for request in [
        "mkdir /boot".to_string(),
        "mkdir /boot/grub2".to_string(),
        format!("write {} /boot/grub2/grub.cfg", grub.display()),
    ] {
        let debugfs = Command::new(tool("debugfs"))
            .args(["-w", "-R", &request, &spec])
            .output()
            .unwrap();
        assert!(debugfs.status.success(), "{debugfs:?}");
    }
    let found = find_grub(&spec).unwrap();
    let expected = ("/boot/grub2/grub.cfg", "linux /vmlinuz ro\n".to_string());
    assert_eq!(found, Some(expected));
    let _ = fs::remove_dir_all(dir);
}

/// A worker killed during a download or a rewrite leaves its temporary files beside the image,
/// one of them a raw copy the size of the disk. Once they are old, the next vm start deletes them;
/// fresh ones may be another worker's rewrite under way, and the image and its marker stay.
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
    for suffix in ["raw", "qcow2", "grub.cfg"] {
        file(&sibling(&image, &format!("{id}.{suffix}")), old);
    }
    // A download's partial file, as client::save names it.
    file(&sibling(&image, &id.to_string()), old);
    file(&image, old);
    file(&sibling(&image, MARKER), old);
    let fresh = sibling(&image, &format!("{}.raw", uuid::Uuid::new_v4().simple()));
    file(&fresh, SystemTime::now() - Duration::from_secs(600));
    remove_stale_temps("vm-stale-test");
    let mut left: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    left.sort();
    let mut expected = vec![sibling(&image, MARKER), fresh, image];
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

/// A qcow2 disk whose root partition has a grub.cfg naming a deleted inode, as debugfs `ln` left
/// real images.
fn corrupt_grub_image(dir: &Path) -> std::path::PathBuf {
    let disk = dir.join("disk.raw");
    let root = ext4(dir);
    let grub = dir.join("grub.cfg");
    let qcow = dir.join("image.qcow2");
    // The small partition stands in for the EFI system partition. The root is the 32 MiB one at
    // 1 MiB, which is where the ext4 image goes.
    let mut disk_bytes = vec![0u8; 48 * 1024 * 1024];
    let table = gpt(&[(34, 2047), (2048, 2048 + 65536 - 1)]);
    disk_bytes[..table.len()].copy_from_slice(&table);
    let root_bytes = fs::read(&root).unwrap();
    disk_bytes[1024 * 1024..1024 * 1024 + root_bytes.len()].copy_from_slice(&root_bytes);
    fs::write(&disk, disk_bytes).unwrap();
    fs::write(
        &grub,
        "menuentry 'Debian' {\n\tlinux\t/boot/vmlinuz root=PARTUUID=abc ro\n\tinitrd\t/boot/initrd.img\n}\n",
    )
    .unwrap();
    let spec = format!("{}?offset={}", disk.display(), 2048 * 512);
    for request in ["mkdir /boot", "mkdir /boot/grub"] {
        let _ = Command::new(tool("debugfs"))
            .args(["-w", "-R", request, &spec])
            .status();
    }
    let planted = Command::new(tool("debugfs"))
        .args([
            "-w",
            "-R",
            &format!("write {} /boot/grub/grub.cfg", grub.display()),
            &spec,
        ])
        .output()
        .unwrap();
    assert!(
        planted.status.success(),
        "{}",
        String::from_utf8_lossy(&planted.stdout)
    );
    // The failure seen on a real image: link the file onto itself the way debugfs ln does, so
    // grub.cfg names a deleted inode. Rewriting has to give it a new one, not only the same bytes.
    let linked = Command::new(tool("debugfs"))
        .args([
            "-w",
            "-R",
            "ln /boot/grub/grub.cfg /boot/grub/grub.cfg.linked",
            &spec,
        ])
        .output()
        .unwrap();
    assert!(
        linked.status.success(),
        "{}",
        String::from_utf8_lossy(&linked.stderr)
    );
    let removed = Command::new(tool("debugfs"))
        .args(["-w", "-R", "rm /boot/grub/grub.cfg.linked", &spec])
        .output()
        .unwrap();
    assert!(
        removed.status.success(),
        "{}",
        String::from_utf8_lossy(&removed.stderr)
    );
    let broken = Command::new(tool("e2fsck"))
        .args(["-fn", &spec])
        .output()
        .unwrap();
    assert!(!broken.status.success(), "the fixture should start corrupt");
    assert!(
        Command::new(tool("qemu-img"))
            .args([
                "convert",
                "-f",
                "raw",
                "-O",
                "qcow2",
                &disk.to_string_lossy(),
                &qcow.to_string_lossy(),
            ])
            .status()
            .unwrap()
            .success()
    );

    qcow
}

/// The image `two_workers_rewrite_one_image_at_once` has its workers rewrite.
fn race_dir() -> std::path::PathBuf {
    crate::workdir::dir("vm-race-test").unwrap()
}

/// One worker's rewrite, run as a process of its own so it shares no state with the other. It
/// starts once the `go` file appears, so both rewrite at the same moment. It gives up after a
/// minute, so a parent that failed before writing `go` leaves no process spinning forever.
#[test]
#[ignore]
fn rewrite_the_race_image() {
    let dir = &race_dir();
    let start = Instant::now();
    while !dir.join("go").exists() {
        assert!(start.elapsed() < Duration::from_secs(60), "no go file");
        std::thread::yield_now();
    }
    ensure_emulated_cmdline(&dir.join("image.qcow2")).unwrap();
}

/// Two workers, separate processes, can boot one emulated image at once. Each has to succeed and
/// leave the edit in place: with fixed temp names, one converted the other's half-written raw copy
/// and installed an image without the boot timeout, or found its files deleted under it.
#[test]
fn two_workers_rewrite_one_image_at_once() {
    let dir = &race_dir();
    let _ = fs::remove_dir_all(dir);
    fs::create_dir_all(dir).unwrap();
    let fixture = dir.join("fixture.qcow2");
    fs::rename(corrupt_grub_image(dir), &fixture).unwrap();
    let qcow = dir.join("image.qcow2");
    // The rewrite takes milliseconds, so one round may not interleave the workers; fifty do.
    for _ in 0..50 {
        let _ = fs::remove_file(dir.join("go"));
        let _ = fs::remove_file(dir.join(".image.qcow2.emulated-cmdline"));
        fs::copy(&fixture, &qcow).unwrap();
        let workers: Vec<_> = (0..2)
            .map(|_| {
                Command::new(std::env::current_exe().unwrap())
                    .args(["vm::tests::rewrite_the_race_image", "--exact", "--ignored"])
                    .args(["--nocapture"])
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()
                    .unwrap()
            })
            .collect();
        fs::write(dir.join("go"), "").unwrap();
        for worker in workers {
            let out = worker.wait_with_output().unwrap();
            let output =
                String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
            assert!(
                out.status.success() && output.contains("1 passed"),
                "{output}"
            );
        }
        let patched = dir.join("patched.raw");
        let (qcow_arg, patched_arg) = (qcow.to_string_lossy(), patched.to_string_lossy());
        let convert = [
            "convert",
            "-f",
            "qcow2",
            "-O",
            "raw",
            &qcow_arg,
            &patched_arg,
        ];
        assert!(
            Command::new(tool("qemu-img"))
                .args(convert)
                .status()
                .unwrap()
                .success()
        );
        let spec = format!("{}?offset={}", patched.display(), 2048 * 512);
        let read = Command::new(tool("debugfs"))
            .args(["-R", "cat /boot/grub/grub.cfg", &spec])
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&read.stdout);
        assert!(text.contains(EMULATED_KERNEL_ARGS), "{text}");
        let check = Command::new(tool("e2fsck"))
            .args(["-fn", &spec])
            .output()
            .unwrap();
        assert!(
            check.status.success(),
            "{}",
            String::from_utf8_lossy(&check.stdout)
        );
        let mut left: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with('.'))
            .collect();
        left.sort();
        assert_eq!(left, [".image.qcow2.emulated-cmdline"]);
    }
    let _ = fs::remove_dir_all(dir);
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

fn gpt(parts: &[(u64, u64)]) -> Vec<u8> {
    let mut disk = vec![0u8; 512 * (2 + 128)];
    disk[512..520].copy_from_slice(b"EFI PART");
    disk[512 + 72..512 + 80].copy_from_slice(&2u64.to_le_bytes());
    disk[512 + 80..512 + 84].copy_from_slice(&128u32.to_le_bytes());
    disk[512 + 84..512 + 88].copy_from_slice(&128u32.to_le_bytes());
    for (i, (first, last)) in parts.iter().enumerate() {
        let at = 512 * 2 + i * 128;
        disk[at] = 1;
        disk[at + 32..at + 40].copy_from_slice(&first.to_le_bytes());
        disk[at + 40..at + 48].copy_from_slice(&last.to_le_bytes());
    }
    disk
}

/// The marker beside a cached vm image is rewritten when the image is: by intern 2's worker too,
/// whose marker is intern 1's, which intern 2 may replace (the directory is 0777) but not write.
/// The new one is 0666 whatever the umask, so whoever comes next can do the same.
#[test]
fn a_marker_someone_else_wrote_is_replaced_and_left_for_anyone() {
    let dir = std::env::temp_dir().join(format!("bettertest-marker-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&dir).unwrap();
    let marker = dir.join(".image.qcow2.emulated-cmdline");
    fs::write(&marker, "v1\n").unwrap();
    // As intern 1's file is to intern 2: there, but not theirs to write.
    fs::set_permissions(&marker, fs::Permissions::from_mode(0o444)).unwrap();
    write_marker(&marker).unwrap();
    assert_eq!(fs::read_to_string(&marker).unwrap(), cmdline_stamp());
    let mode = fs::metadata(&marker).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o666, "{mode:o}");
    fs::remove_dir_all(dir).unwrap();
}

/// Two workers, maybe two users, can rewrite one marker at once. Neither may fail for the other,
/// and what they leave is one whole marker, still 0666.
#[test]
fn markers_rewritten_at_once_all_succeed() {
    let dir = std::env::temp_dir().join(format!("bettertest-marker-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&dir).unwrap();
    let marker = dir.join(".image.qcow2.emulated-cmdline");
    let start = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(|| {
                start.wait();
                for _ in 0..500 {
                    write_marker(&marker).unwrap();
                }
            });
        }
    });
    assert_eq!(fs::read_to_string(&marker).unwrap(), cmdline_stamp());
    let mode = fs::metadata(&marker).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o666, "{mode:o}");
    let names: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, [".image.qcow2.emulated-cmdline"]);
    fs::remove_dir_all(dir).unwrap();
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
    let meta_data = "instance-id: configured\nlocal-hostname: bettertest-vm\n";
    assert_eq!(meta.as_deref(), Some(meta_data));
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

/// Timeouts an earlier worker wrote, with other values, give way to these rather than stack: the
/// kernel would take the last of each, but the line would grow with every change. Other words of
/// the line stay as they were, in their order.
#[test]
fn old_timeout_values_give_way_to_the_new_ones() {
    let cfg = "\tlinux /vmlinuz systemd.default_device_timeout_sec=90 ro \
               systemd.default_timeout_start_sec=120 quiet\n";
    let extended = extend_linux_cmdline(cfg).unwrap();
    assert_eq!(
        extended,
        format!("\tlinux /vmlinuz ro quiet {EMULATED_KERNEL_ARGS}\n")
    );
    // Only grub's linux commands: a word that starts like one, or a linux16, is something else.
    let others = "linuxfoo /x\nlinux16 /x\n# linux /x\n";
    let err = extend_linux_cmdline(others).unwrap_err();
    assert!(err.contains("no linux command"), "{err}");
}

/// A GPT header cut short, or one whose entries are not what a worker parses, is an error, never
/// an index out of bounds.
#[test]
fn a_gpt_this_worker_cannot_read_is_refused() {
    let disk = gpt(&[(10, 19)]);
    for len in [520, 512 + 80, 512 + 87] {
        let err = largest_partition_offset(&disk[..len]).unwrap_err();
        assert_eq!(err, "truncated partition table", "{len}");
    }
    let unusual = "vm image has a GPT this worker will not parse";
    for (count, size) in [(129u32, 128u32), (128, 64), (128, 1024)] {
        let mut disk = gpt(&[(10, 19)]);
        disk[512 + 80..512 + 84].copy_from_slice(&count.to_le_bytes());
        disk[512 + 84..512 + 88].copy_from_slice(&size.to_le_bytes());
        let err = largest_partition_offset(&disk).unwrap_err();
        assert_eq!(err, unusual, "{count} of {size}");
    }
    // Bigger entries than 128 bytes are read at their own size.
    let mut wide = vec![0u8; 512 * 2 + 4 * 256];
    wide[512..520].copy_from_slice(b"EFI PART");
    wide[512 + 72..512 + 80].copy_from_slice(&2u64.to_le_bytes());
    wide[512 + 80..512 + 84].copy_from_slice(&4u32.to_le_bytes());
    wide[512 + 84..512 + 88].copy_from_slice(&256u32.to_le_bytes());
    for (i, (first, last)) in [(10u64, 19u64), (100, 999)].iter().enumerate() {
        let at = 512 * 2 + i * 256;
        wide[at] = 1;
        wide[at + 32..at + 40].copy_from_slice(&first.to_le_bytes());
        wide[at + 40..at + 48].copy_from_slice(&last.to_le_bytes());
    }
    assert_eq!(largest_partition_offset(&wide), Ok(100 * 512));
}

/// debugfs exits 0 on a disk that holds no filesystem, saying so only in what it prints: that is
/// a failure all the same, as is a tool that exits non-zero, with what it said.
#[test]
fn tools_that_fail_say_so_whatever_their_exit_status() {
    let dir = &crate::workdir::dir("vm-tool-test").unwrap();
    let _ = fs::remove_dir_all(dir);
    fs::create_dir_all(dir).unwrap();
    let zeros = dir.join("zeros.img");
    fs::write(&zeros, vec![0u8; 1 << 20]).unwrap();
    let spec = zeros.display().to_string();
    let err = debugfs(&["-R", "cat /boot/grub/grub.cfg", &spec]).unwrap_err();
    assert!(err.starts_with("debugfs failed: "), "{err}");
    assert!(err.contains("Bad magic"), "{err}");
    let err = find_grub(&spec).unwrap_err();
    assert!(err.contains("Bad magic"), "{err}");
    let err = run_tool("e2fsck", &["-fn", &spec]).unwrap_err();
    assert!(err.starts_with("e2fsck failed: "), "{err}");
    let _ = fs::remove_dir_all(dir);
}

/// A caller that hangs up while its vm boots (a boss restarting, say) drops `start` midway: the
/// vm's directory, its disk and its cloud-init config go with it, as they do when a boot fails.
#[tokio::test]
async fn a_vm_whose_caller_hangs_up_while_it_boots_leaves_nothing() {
    let url = "http://bettertest.invalid/hangs-up.qcow2";
    let images = crate::workdir::dir("vm-images").unwrap();
    let base = images.join(format!("{}.qcow2", crate::worker::cache_key(url)));
    let created = ["create", "-q", "-f", "qcow2", &base.to_string_lossy(), "1M"];
    run_tool("qemu-img", &created).unwrap();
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
#[tokio::test(flavor = "multi_thread")]
#[ignore = "boots a real cloud VM and runs OS package updates"]
async fn arch_update_and_reboot() {
    verify_worker_update_and_reboot(UpdateDistro {
        name: "arch",
        image_url: "https://geo.mirror.pkgbuild.com/images/latest/Arch-Linux-x86_64-cloudimg.qcow2",
        arch: bettertest_shared::Arch::X86_64,
        baseline_log_lines: "wc -l /var/log/pacman.log 2>/dev/null | awk '{print $1+0}'",
        verify_pkg_log: r#"tail -n +$((BEFORE_LOG_LINES + 1)) /var/log/pacman.log | grep -q "starting full system upgrade""#,
    })
    .await;
}
