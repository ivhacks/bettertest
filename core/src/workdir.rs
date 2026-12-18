// Everything bettertest keeps on disk lives under one directory, shared by every unix user on the
// machine. Intern 1 runs bettertest, then intern 2 logs in as a different user and runs the same
// commands, so directories we create are 0777 and files 0666. umask would quietly turn those into
// 0755/0644 and lock intern 2 out, so permissions are set explicitly right after creating. Only
// the creator can chmod, which is fine: the creator is the only one who ever needs to.

use std::{
    fs::{self, File, Permissions},
    io::{self, ErrorKind},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

// /tmp is tmpfs on fedora and empties on reboot. /var/tmp survives reboot and anyone can write it.
const ROOT: &str = if cfg!(test) {
    "/var/tmp/bettertest-test"
} else {
    "/var/tmp/bettertest"
};

/// `/var/tmp/bettertest/<name>` ("" for itself), created if it does not exist yet.
pub fn dir(name: &str) -> io::Result<PathBuf> {
    shared_dir(Path::new(ROOT))?;
    let path = Path::new(ROOT).join(name);
    shared_dir(&path)?;
    Ok(path)
}

pub fn shared_dir(path: &Path) -> io::Result<()> {
    match fs::create_dir(path) {
        Ok(()) => fs::set_permissions(path, Permissions::from_mode(0o777)),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e),
    }
}

/// Opens the tree at directory `path` to every user, 0777 directories and 0666 files, and removes
/// whatever else it holds: links, which could lead out of it, and pipes or devices. Ok is the size
/// of its files.
pub fn share_tree(path: &Path) -> io::Result<u64> {
    fs::set_permissions(path, Permissions::from_mode(0o777))?;
    let mut size = 0;
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            size += share_tree(&entry.path())?;
        } else if kind.is_file() {
            fs::set_permissions(entry.path(), Permissions::from_mode(0o666))?;
            size += entry.metadata()?.len();
        } else {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(size)
}

/// Creates `path` as an empty 0666 file. Fails if it already exists.
pub fn new_shared_file(path: &Path) -> io::Result<File> {
    let file = File::create_new(path)?;
    file.set_permissions(Permissions::from_mode(0o666))?;
    Ok(file)
}

/// Writes `text` into a new file at `path` that has `mode`, replacing any there.
pub fn write_with_mode(path: &Path, text: &str, mode: u32) -> io::Result<()> {
    let _ = fs::remove_file(path);
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(path)?;
    io::Write::write_all(&mut file, text.as_bytes())?;
    // umask may have taken some of that away.
    file.set_permissions(Permissions::from_mode(mode))
}

/// A file removed when this is dropped: a temporary one goes, whatever happens before then.
pub struct RemoveOnDrop(pub PathBuf);

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    path.with_file_name(format!(".{name}.{suffix}"))
}

#[cfg(test)]
#[path = "../test/workdir.rs"]
mod tests;
