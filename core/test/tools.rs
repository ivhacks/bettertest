// Tests of tools.rs, a child module of it (see the #[path] at its end), so they
// reach what it keeps private.

use super::path;
use std::{os::unix::fs::PermissionsExt, process::Command};

/// Each program runs from where it was written out, with nothing from the machine: a dynamically
/// linked one would need the machine's libc, and its loader on the machine's path.
#[test]
fn every_tool_runs_static_from_the_directory_it_is_unpacked_into() {
    for (tool, flag, says) in [
        ("qemu-system-x86_64", "--version", "QEMU emulator version"),
        ("qemu-system-aarch64", "--version", "QEMU emulator version"),
        ("qemu-img", "--version", "qemu-img version"),
        ("debugfs", "-V", "debugfs"),
        ("e2fsck", "-V", "e2fsck"),
        ("ssh", "-V", "OpenSSH"),
        ("ssh-keygen", "--help", "usage: ssh-keygen"),
        ("scp", "--help", "usage: scp"),
    ] {
        let program = path(tool).unwrap();
        let segments = segments(&std::fs::read(&program).unwrap());
        assert!(!segments.is_empty(), "{tool} is not an ELF executable");
        assert!(
            !segments.contains(&PT_INTERP) && !segments.contains(&PT_DYNAMIC),
            "{tool} is dynamically linked"
        );
        let mode = std::fs::metadata(&program).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755, "{tool}");
        let output = Command::new(&program)
            .env_clear()
            .arg(flag)
            .output()
            .unwrap();
        let text =
            String::from_utf8_lossy(&output.stdout) + String::from_utf8_lossy(&output.stderr);
        assert!(text.contains(says), "{tool} {flag}: {text}");
    }
}

const PT_DYNAMIC: u32 = 2;
const PT_INTERP: u32 = 3;

/// The kinds of the segments a 64-bit little-endian ELF file has. A static executable has neither
/// a program interpreter (the dynamic loader) nor a dynamic section, as readelf -l shows.
fn segments(elf: &[u8]) -> Vec<u32> {
    if elf.len() < 64 || &elf[..5] != b"\x7fELF\x02" {
        return vec![];
    }
    let at = |offset: usize, len: usize| {
        elf[offset..offset + len]
            .iter()
            .rev()
            .fold(0usize, |n, b| n << 8 | *b as usize)
    };
    let (table, size, count) = (at(0x20, 8), at(0x36, 2), at(0x38, 2));
    (0..count).map(|i| at(table + i * size, 4) as u32).collect()
}

/// The firmware qemu loads sits beside it, where `-L` points.
#[test]
fn firmware_is_beside_qemu() {
    let dir = path("").unwrap();
    for firmware in [
        "bios-256k.bin",
        "kvmvapic.bin",
        "vgabios-stdvga.bin",
        "efi-virtio.rom",
        "edk2-aarch64-code.fd",
    ] {
        assert!(
            dir.join(firmware).metadata().unwrap().len() > 0,
            "{firmware}"
        );
    }
}

/// A test run unpacks into a workdir of its own and deletes only that one's older versions: run on
/// a machine that is also a real worker, it once replaced the tools that worker was using with its
/// own. The planted version stands for that worker's, in the real workdir, made the way it would
/// be (0777) if it is not there yet.
#[test]
fn unpacking_leaves_a_real_workers_tools_alone() {
    let real = std::path::Path::new("/var/tmp/bettertest/tools");
    for dir in [real.parent().unwrap(), real] {
        crate::workdir::shared_dir(dir).unwrap();
    }
    let theirs = real.join(format!("real-worker-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir(&theirs).unwrap();
    std::fs::write(theirs.join("qemu-img"), "in use").unwrap();
    let ours = super::unpack();
    let survived = std::fs::read_to_string(theirs.join("qemu-img"));
    std::fs::remove_dir_all(&theirs).unwrap();
    assert_eq!(survived.unwrap(), "in use");
    assert!(!ours.unwrap().starts_with(real));
}

/// Unpacking again finds this version's tools in place and leaves them as they are: looked for on
/// every call, not once a process, which kept a tool that went gone until a restart. One that went
/// meanwhile (systemd-tmpfiles ages out what /var/tmp has not touched in 30 days) is written out
/// again, whole and runnable, and an older version's go then. What starts with a dot stays: the
/// partial file of an unpacking under way, another worker's, which renames it into place when it
/// is done.
#[test]
fn a_tool_that_went_is_written_again_and_older_versions_go() {
    let ours = path("").unwrap();
    let tools = ours.parent().unwrap().to_path_buf();
    let unique = uuid::Uuid::new_v4().simple();
    let older = tools.join(format!("older-{unique}"));
    let partial = tools.join(format!(".{unique}"));
    std::fs::create_dir(&older).unwrap();
    std::fs::write(older.join("qemu-img"), "old").unwrap();
    std::fs::write(&partial, "half").unwrap();
    let marker = ours.join(format!("marker-{unique}"));
    std::fs::write(&marker, "left alone").unwrap();
    // A license, which no test runs, so taking it away fails nothing running beside this.
    let license = super::Tools::iter()
        .find(|name| name.starts_with("LICENSE"))
        .unwrap();
    let whole = std::fs::read(ours.join(&*license)).unwrap();
    std::fs::remove_file(ours.join(&*license)).unwrap();
    let again = path(&license);
    let (older_left, partial_left) = (older.exists(), partial.exists());
    let marker_left = std::fs::read_to_string(&marker);
    let _ = std::fs::remove_dir_all(&older);
    let _ = std::fs::remove_file(&partial);
    let _ = std::fs::remove_file(&marker);
    let again = again.unwrap();
    assert_eq!(again, ours.join(&*license));
    assert_eq!(std::fs::read(&again).unwrap(), whole);
    let mode = std::fs::metadata(&again).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o755);
    assert!(!older_left, "an older version stayed");
    assert!(partial_left, "a partial unpacking went");
    assert_eq!(marker_left.unwrap(), "left alone");
}
