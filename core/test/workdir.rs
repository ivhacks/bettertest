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

/// The root itself is `dir("")`, and every directory under it is open to all.
#[test]
fn the_workdir_and_what_it_holds_are_open_to_all() {
    let root = dir("").unwrap();
    assert_eq!(root, Path::new(ROOT).join(""));
    assert_eq!(mode(&root), 0o777);
    let name = format!("tests-{}", uuid::Uuid::new_v4());
    let made = dir(&name).unwrap();
    assert_eq!(made, Path::new(ROOT).join(&name));
    assert_eq!(mode(&made), 0o777);
    assert_eq!(dir(&name).unwrap(), made);
    fs::remove_dir(made).unwrap();
}

/// The tests keep out of a real worker's files.
#[test]
fn the_tests_have_a_workdir_of_their_own() {
    assert_eq!(ROOT, "/var/tmp/bettertest-test");
}

/// A link to a directory goes as a link: what it leads to, outside the tree, stays as it was.
#[test]
fn a_link_out_of_a_shared_tree_goes_and_its_target_stays() {
    let base = dir("tests").unwrap().join(uuid::Uuid::new_v4().to_string());
    let (tree, outside) = (base.join("tree"), base.join("outside"));
    fs::create_dir_all(tree.join("a/b/c")).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("secret"), "keep").unwrap();
    fs::set_permissions(&outside, Permissions::from_mode(0o700)).unwrap();
    fs::set_permissions(outside.join("secret"), Permissions::from_mode(0o600)).unwrap();
    symlink(&outside, tree.join("a/out")).unwrap();
    symlink("/nowhere/at/all", tree.join("a/b/dangling")).unwrap();
    fs::write(tree.join("a/b/c/deep"), "12345").unwrap();
    fs::write(tree.join("empty"), "").unwrap();
    fs::set_permissions(tree.join("a/b/c/deep"), Permissions::from_mode(0o000)).unwrap();

    assert_eq!(share_tree(&tree).unwrap(), 5);
    assert!(fs::symlink_metadata(tree.join("a/out")).is_err());
    assert!(fs::symlink_metadata(tree.join("a/b/dangling")).is_err());
    assert_eq!(mode(&tree.join("a/b/c")), 0o777);
    assert_eq!(mode(&tree.join("a/b/c/deep")), 0o666);
    assert_eq!(mode(&tree.join("empty")), 0o666);
    assert_eq!(mode(&outside), 0o700);
    assert_eq!(mode(&outside.join("secret")), 0o600);
    assert_eq!(fs::read_to_string(outside.join("secret")).unwrap(), "keep");
    fs::remove_dir_all(base).unwrap();
}

/// An empty tree is shared too, and holds nothing.
#[test]
fn an_empty_shared_tree_holds_nothing() {
    let tree = dir("tests").unwrap().join(uuid::Uuid::new_v4().to_string());
    fs::create_dir(&tree).unwrap();
    fs::set_permissions(&tree, Permissions::from_mode(0o500)).unwrap();
    assert_eq!(share_tree(&tree).unwrap(), 0);
    assert_eq!(mode(&tree), 0o777);
    fs::remove_dir(tree).unwrap();
}

/// A tree that is not there is an error, not an empty one.
#[test]
fn a_shared_tree_that_is_not_there_is_an_error() {
    let tree = dir("tests").unwrap().join(uuid::Uuid::new_v4().to_string());
    let missing = share_tree(&tree).unwrap_err();
    assert_eq!(missing.kind(), ErrorKind::NotFound);
}

/// A file written with a mode holds exactly the text, an empty one too, and takes the place of a
/// link there rather than writing through it.
#[test]
fn a_file_written_with_a_mode_replaces_a_link_rather_than_follow_it() {
    let base = dir("tests").unwrap().join(uuid::Uuid::new_v4().to_string());
    fs::create_dir(&base).unwrap();
    let (target, path) = (base.join("target"), base.join("file"));
    fs::write(&target, "untouched").unwrap();
    symlink(&target, &path).unwrap();
    write_with_mode(&path, "", 0o400).unwrap();
    assert!(
        !fs::symlink_metadata(&path)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "");
    assert_eq!(mode(&path), 0o400);
    assert_eq!(fs::read_to_string(&target).unwrap(), "untouched");
    // A mode past what umask would ever allow, set bits and all.
    write_with_mode(&path, "line\nline\n", 0o777).unwrap();
    assert_eq!(mode(&path), 0o777);
    assert_eq!(fs::read_to_string(&path).unwrap(), "line\nline\n");
    fs::remove_dir_all(base).unwrap();
}

/// A file in a directory that is not there is an error, not a quietly made tree.
#[test]
fn a_file_written_where_there_is_no_directory_is_an_error() {
    let base = dir("tests").unwrap().join(uuid::Uuid::new_v4().to_string());
    let failed = write_with_mode(&base.join("file"), "x", 0o600).unwrap_err();
    assert_eq!(failed.kind(), ErrorKind::NotFound);
    let failed = new_shared_file(&base.join("file")).map(drop).unwrap_err();
    assert_eq!(failed.kind(), ErrorKind::NotFound);
}

/// A sibling of a hidden file, or of one with no extension, is hidden beside it all the same.
#[test]
fn a_sibling_of_any_file_is_hidden_beside_it() {
    assert_eq!(
        sibling(Path::new("/var/tmp/x/.cfg"), "tmp"),
        Path::new("/var/tmp/x/..cfg.tmp")
    );
    assert_eq!(
        sibling(Path::new("relative/name"), "a"),
        Path::new("relative/.name.a")
    );
    assert_eq!(
        sibling(Path::new("image.qcow2"), "b"),
        Path::new(".image.qcow2.b")
    );
}
