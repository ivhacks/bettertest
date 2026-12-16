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
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&tree), 0o777);
    assert_eq!(mode(&tree.join("data")), 0o777);
    assert_eq!(mode(&tree.join("index.html")), 0o666);
    assert_eq!(mode(&tree.join("data/a.zip")), 0o666);
    fs::remove_dir_all(tree).unwrap();
}
