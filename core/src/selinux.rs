//! Warns at startup when this binary's SELinux label is one that the systemd starting it, or that
//! would start it as a service, may not execute: systemd then fails it with 203/EXEC once SELinux
//! is enforcing. That happens to a binary moved into place from /tmp, which keeps /tmp's label.

use std::path::Path;

const SELINUX: &str = "/sys/fs/selinux";
const SYSTEMD: &str = "system_u:system_r:init_t:s0";

/// Logs the warning, if there is one. Silent where SELinux is off.
pub fn warn_if_systemd_cannot_execute() {
    if let Some(warning) = warning() {
        eprintln!("{warning}");
    }
}

fn warning() -> Option<String> {
    // Absent where SELinux is disabled or not built in.
    let enforcing = std::fs::read_to_string(Path::new(SELINUX).join("enforce")).ok()?;
    let exe = std::env::current_exe().ok()?;
    let label = label(&exe)?;
    let manager = manager()?;
    if may_execute(&manager, &label)? {
        return None;
    }
    Some(message(&exe, &label, &manager, enforcing.trim() == "1"))
}

/// The SELinux context of the file at `path`, such as `system_u:object_r:bin_t:s0`.
fn label(path: &Path) -> Option<String> {
    let mut buf = [0; 256];
    let len = rustix::fs::getxattr(path, "security.selinux", &mut buf[..]).ok()?;
    let value = buf.get(..len)?;
    let value = value.strip_suffix(&[0]).unwrap_or(value);
    Some(String::from_utf8_lossy(value).into_owned())
}

/// The context of the systemd that starts this process as a service, or would. Started by systemd,
/// its parent is that systemd: PID 1 (`init_t`) for a system service, the user's systemd
/// (usually `unconfined_t`, which may execute labels `init_t` may not) for a user one. Started
/// otherwise, such as from a shell, PID 1 stands in for a system service, unless the binary is in
/// the home directory, where user services keep theirs.
fn manager() -> Option<String> {
    let parent = rustix::process::getppid()?;
    if std::fs::read_to_string(format!("/proc/{parent}/comm"))
        .is_ok_and(|comm| comm.trim() == "systemd")
    {
        return context(parent);
    }
    let exe = std::env::current_exe().ok()?;
    let home = std::env::home_dir()?;
    if exe.starts_with(home) {
        return context(rustix::process::getpid());
    }
    Some(SYSTEMD.into())
}

fn context(pid: impl std::fmt::Display) -> Option<String> {
    let context = std::fs::read_to_string(format!("/proc/{pid}/attr/current")).ok()?;
    Some(context.trim_end_matches('\0').trim().to_string())
}

/// Whether the policy lets a process in context `subject` execute a file labeled `file`, asked of
/// the kernel's policy interface. None if it cannot be asked.
fn may_execute(subject: &str, file: &str) -> Option<bool> {
    use std::io::{Read, Write};
    let class = selinux_number("class/file/index")?;
    let execute = 1u32.checked_shl(selinux_number("class/file/perms/execute")?.checked_sub(1)?)?;
    // One transaction per open: a query written, then its answer read.
    let mut access = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(Path::new(SELINUX).join("access"))
        .ok()?;
    access
        .write_all(format!("{subject} {file} {class} {execute:x}").as_bytes())
        .ok()?;
    let mut answer = String::new();
    access.read_to_string(&mut answer).ok()?;
    let allowed = u32::from_str_radix(answer.split_whitespace().next()?, 16).ok()?;
    Some(allowed & execute != 0)
}

fn selinux_number(file: &str) -> Option<u32> {
    std::fs::read_to_string(Path::new(SELINUX).join(file))
        .ok()?
        .trim()
        .parse()
        .ok()
}

fn message(exe: &Path, label: &str, manager: &str, enforcing: bool) -> String {
    let exe = exe.display();
    // The third field of user:role:type:level.
    let kind = label.split(':').nth(2).unwrap_or(label);
    let manager_kind = manager.split(':').nth(2).unwrap_or(manager);
    let mode = if enforcing { "enforcing" } else { "permissive" };
    let outcome = if enforcing {
        "so systemd fails to start it as a service (status=203/EXEC)"
    } else {
        "so systemd fails to start it as a service (status=203/EXEC) once SELinux is enforcing"
    };
    format!(
        "warning: {exe} has SELinux label {label}, and SELinux is {mode}: systemd ({manager_kind}) \
         may not execute files labeled {kind}, {outcome}. To fix it, give it the label policy \
         assigns to its location with `sudo restorecon {exe}`, or install it by writing it there \
         rather than moving it in from /tmp, which keeps /tmp's label"
    )
}

#[cfg(test)]
#[path = "../test/selinux.rs"]
mod tests;
