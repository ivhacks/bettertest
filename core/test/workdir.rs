// Tests of workdir.rs, a child module of it (see the #[path] at its end).

use super::*;
use std::os::unix::fs::symlink;

/// A tree a task made, unpacked on the boss, is opened to every user, and keeps only its files and
/// directories: a link could lead anywhere, and a pipe would hang whoever reads it.
#[test]
fn a_shared_tree_is_open_to_all_and_holds_only_files_and_directories() {
    let tree = dir("tests").unwrap().join(uuid::Uuid::new_v4().to_string());
    fs::create_dir_all(tree.join("data")).unwrap();
    fs::write(tree.join("index.html"), "report").unwrap();
    fs::write(tree.join("data/a.zip"), "zip").unwrap();
    symlink("/etc/passwd", tree.join("data/passwd")).unwrap();
    let made = std::process::Command::new("mkfifo")
        .arg(tree.join("data/pipe"))
        .status();
    assert!(made.unwrap().success());
    fs::set_permissions(tree.join("data"), Permissions::from_mode(0o700)).unwrap();

    assert_eq!(
        share_tree(&tree).unwrap(),
        "report".len() as u64 + "zip".len() as u64
    );
    let mut left: Vec<String> = fs::read_dir(tree.join("data"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    assert_eq!(left, ["a.zip"]);
    assert_eq!(mode(&tree), 0o777);
    assert_eq!(mode(&tree.join("data")), 0o777);
    assert_eq!(mode(&tree.join("index.html")), 0o666);
    assert_eq!(mode(&tree.join("data/a.zip")), 0o666);
    fs::remove_dir_all(tree).unwrap();
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

/// A directory made for everyone is 0777 whatever the umask, and making it again is no error.
#[test]
fn a_shared_dir_is_open_to_all_and_made_once() {
    let path = dir("tests").unwrap().join(uuid::Uuid::new_v4().to_string());
    shared_dir(&path).unwrap();
    assert_eq!(mode(&path), 0o777);
    shared_dir(&path).unwrap();
    // A parent that is not there is an error, not a quietly made tree.
    assert!(shared_dir(&path.join("a/b")).is_err());
    fs::remove_dir_all(path).unwrap();
}

/// A shared file is 0666 and new: one already there is never taken over.
#[test]
fn a_shared_file_is_open_to_all_and_never_one_already_there() {
    let path = dir("tests").unwrap().join(uuid::Uuid::new_v4().to_string());
    drop(new_shared_file(&path).unwrap());
    assert_eq!(mode(&path), 0o666);
    let again = new_shared_file(&path).map(drop).unwrap_err();
    assert_eq!(again.kind(), ErrorKind::AlreadyExists);
    fs::remove_file(path).unwrap();
}

/// A file written with a mode has that mode, umask or not, and replaces one there, even one its
/// writer may not write: secrets are 0444 and 0400, and a git credential 0600.
#[test]
fn a_file_written_with_a_mode_has_it_and_replaces_one_there() {
    let path = dir("tests").unwrap().join(uuid::Uuid::new_v4().to_string());
    write_with_mode(&path, "old", 0o444).unwrap();
    assert_eq!(mode(&path), 0o444);
    write_with_mode(&path, "new", 0o600).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "new");
    assert_eq!(mode(&path), 0o600);
    fs::remove_file(path).unwrap();
}

/// A temporary goes when dropped, and one already gone is no error.
#[test]
fn a_file_removed_on_drop_goes() {
    let path = dir("tests").unwrap().join(uuid::Uuid::new_v4().to_string());
    fs::write(&path, "temp").unwrap();
    drop(RemoveOnDrop(path.clone()));
    assert!(!path.exists());
    drop(RemoveOnDrop(path));
}

/// A sibling is hidden beside its file, so a directory listing of finished ones skips it.
#[test]
fn a_sibling_is_hidden_beside_its_file() {
    let path = Path::new("/var/tmp/x/app.deb");
    assert_eq!(sibling(path, "1a2b"), Path::new("/var/tmp/x/.app.deb.1a2b"));
}
