// Tests of selinux.rs, a child module of it (see the #[path] at its end), so they
// reach what it keeps private.

use super::*;
use std::{path::PathBuf, process::Command};

fn selinux_enabled() -> bool {
    // enforce can exist on a stub selinuxfs whose policy cannot be asked: skip unless an
    // execute check actually answers.
    may_execute(SYSTEMD, "system_u:object_r:bin_t:s0").is_some()
}

#[test]
fn systemd_may_execute_bin_t_but_not_tmp_or_home_labels() {
    if !selinux_enabled() {
        return;
    }
    let may = |kind| may_execute(SYSTEMD, &format!("system_u:object_r:{kind}:s0"));
    for kind in ["bin_t", "usr_t", "lib_t", "home_bin_t"] {
        assert_eq!(may(kind), Some(true), "{kind}");
    }
    for kind in [
        "user_tmp_t",
        "tmp_t",
        "user_home_t",
        "gconf_home_t",
        "var_t",
        "unlabeled_t",
    ] {
        assert_eq!(may(kind), Some(false), "{kind}");
    }
}

#[test]
fn a_user_session_may_execute_tmp_and_home_labels() {
    if !selinux_enabled() {
        return;
    }
    let user = "unconfined_u:unconfined_r:unconfined_t:s0";
    for kind in ["user_tmp_t", "user_home_t", "gconf_home_t"] {
        let file = format!("system_u:object_r:{kind}:s0");
        assert_eq!(may_execute(user, &file), Some(true), "{kind}");
    }
}

#[test]
fn the_warning_names_the_path_label_mode_and_fix() {
    let exe = Path::new("/usr/local/bin/bettertest");
    let label = "unconfined_u:object_r:user_tmp_t:s0";
    assert_eq!(
        message(exe, label, SYSTEMD, true),
        "warning: /usr/local/bin/bettertest has SELinux label unconfined_u:object_r:user_tmp_t:s0, \
         and SELinux is enforcing: systemd (init_t) may not execute files labeled user_tmp_t, so \
         systemd fails to start it as a service (status=203/EXEC). To fix it, give it the label \
         policy assigns to its location with `sudo restorecon /usr/local/bin/bettertest`, or \
         install it by writing it there rather than moving it in from /tmp, which keeps /tmp's \
         label"
    );
    let permissive = message(exe, label, SYSTEMD, false);
    assert!(permissive.contains("SELinux is permissive"), "{permissive}");
    assert!(
        permissive.contains("once SELinux is enforcing"),
        "{permissive}"
    );
}

/// The binary cargo built for this test run. The unit test binary itself sits somewhere under the
/// profile directory (deps/, or build/ with a coverage or sanitizer wrapper), beside `bettertest`.
fn bettertest() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    exe.ancestors()
        .map(|dir| dir.join("bettertest"))
        .find(|path| path.is_file())
        .unwrap_or_else(|| panic!("no bettertest beside {}", exe.display()))
}

/// What `binary` says on stderr started as `args`, which stop it at once: a worker or boss that
/// started for real would take every container, task and run of a worker or boss on this machine
/// as its own, left over from one that died.
fn stderr_of(binary: &Path, args: &[&str]) -> String {
    let out = Command::new(binary).args(args).output().unwrap();
    assert!(!out.status.success(), "{args:?} started");
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// A worker refused its label, and a boss its sources: each warns, then stops.
const STOPS: [&[&str]; 2] = [
    &["worker", "--label", "not a label"],
    &["boss", "--sources", "/nonexistent/sources.txt"],
];

#[test]
fn a_binary_labeled_user_tmp_t_warns_at_startup_and_a_bin_t_one_does_not() {
    if !selinux_enabled() {
        return;
    }
    let built = bettertest();
    assert!(
        built.exists(),
        "build bettertest first: {}",
        built.display()
    );
    // Not the temp directory, which may be the home directory or a small tmpfs: /var/tmp is labeled
    // tmp_t, and a copy made there user_tmp_t, as in /tmp.
    let dir = Scratch(
        PathBuf::from("/var/tmp").join(format!("bettertest-selinux-{}", std::process::id())),
    );
    std::fs::create_dir_all(&dir.0).unwrap();
    let copy = dir.0.join("bettertest");
    // Written by cp, not this process: a test on another thread forking meanwhile would hold the
    // copy open for writing until its child's exec, and running the copy would fail, "Text file busy".
    let copied = Command::new("cp").arg(&built).arg(&copy).status().unwrap();
    assert!(
        copied.success(),
        "cp {} {}",
        built.display(),
        copy.display()
    );

    // A fresh file in the temp directory gets its label, user_tmp_t under /tmp.
    let copied_label = label(&copy).unwrap();
    assert!(copied_label.contains(":user_tmp_t:"), "{copied_label}");
    for args in STOPS {
        let stderr = stderr_of(&copy, args);
        assert!(
            stderr.contains("may not execute files labeled user_tmp_t"),
            "{stderr}"
        );
    }
    // Other subcommands stay quiet.
    let version = Command::new(&copy).arg("--version").output().unwrap();
    assert!(!String::from_utf8_lossy(&version.stderr).contains("SELinux"));

    if Command::new("chcon")
        .args(["-t", "bin_t"])
        .arg(&copy)
        .status()
        .is_ok_and(|s| s.success())
    {
        assert!(label(&copy).unwrap().contains(":bin_t:"));
        for args in STOPS {
            let stderr = stderr_of(&copy, args);
            assert!(!stderr.contains("SELinux"), "{stderr}");
        }
    }
}

/// A directory removed when the test ends, failing or not.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
