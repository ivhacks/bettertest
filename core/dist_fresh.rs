// What `trunk build --release` compiles into frontend/dist. shared is in that wasm: the page
// deserializes the boss's snapshots with it, so a shared change leaves an older dist unable to
// read them. The workspace Cargo.toml (its release profile) and Cargo.lock (the crates that
// profile builds) are inputs too. Tests are not: trunk leaves cfg(test) off, and frontend/test
// and shared/test are compiled only then.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

const FILES: &[&str] = &[
    "Cargo.toml",
    "Cargo.lock",
    "frontend/Cargo.toml",
    "frontend/Trunk.toml",
    "frontend/index.html",
    "frontend/style.css",
    "shared/Cargo.toml",
];

const DIRS: &[&str] = &["frontend/src", "frontend/assets", "shared/src"];

/// Every file trunk reads while building the wasm, under `repo`.
pub fn wasm_inputs(repo: &Path) -> io::Result<Vec<PathBuf>> {
    let mut inputs = Vec::new();
    for rel in FILES {
        let path = repo.join(rel);
        if !path.is_file() {
            return Err(io::Error::other(format!(
                "{rel} is part of the wasm build but is not there"
            )));
        }
        inputs.push(path);
    }
    for rel in DIRS {
        walk(&repo.join(rel), &mut inputs)
            .map_err(|e| io::Error::new(e.kind(), format!("{rel}, part of the wasm build: {e}")))?;
    }
    inputs.sort();
    inputs.dedup();
    Ok(inputs)
}

/// Inputs modified after `index` (frontend/dist/index.html, which trunk rewrites when it builds).
/// Newest first.
pub fn newer_than(index: &Path, inputs: &[PathBuf]) -> io::Result<Vec<PathBuf>> {
    let built = index.metadata()?.modified()?;
    let mut stale = Vec::new();
    for path in inputs {
        let modified = path.metadata()?.modified()?;
        if modified > built {
            stale.push((modified, path.clone()));
        }
    }
    stale.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    Ok(stale.into_iter().map(|(_, path)| path).collect())
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            walk(&path, out)?;
        } else if path.is_file() {
            out.push(path);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    fn repo() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .canonicalize()
            .unwrap()
    }

    fn set_mtime(path: &Path, time: SystemTime) {
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(time)
            .unwrap();
    }

    #[test]
    fn the_wasm_is_built_from_the_frontend_and_from_shared() {
        let repo = repo();
        let inputs = wasm_inputs(&repo).unwrap();
        let has = |rel: &str| inputs.contains(&repo.join(rel));
        assert!(has("Cargo.toml"));
        assert!(has("Cargo.lock"));
        assert!(has("frontend/Cargo.toml"));
        assert!(has("frontend/Trunk.toml"));
        assert!(has("frontend/index.html"));
        assert!(has("frontend/style.css"));
        assert!(has("frontend/src/main.rs"));
        assert!(has("shared/Cargo.toml"));
        assert!(has("shared/src/lib.rs"));
        assert!(
            inputs
                .iter()
                .any(|path| path.starts_with(repo.join("frontend/assets")))
        );
        assert!(
            inputs
                .iter()
                .all(|path| !path.starts_with(repo.join("frontend/test")))
        );
        assert!(
            inputs
                .iter()
                .all(|path| !path.starts_with(repo.join("shared/test")))
        );
        assert!(
            inputs
                .iter()
                .all(|path| !path.starts_with(repo.join("core")))
        );
    }

    #[test]
    fn an_input_newer_than_index_html_is_stale() {
        let dir =
            std::env::temp_dir().join(format!("bettertest-dist-fresh-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let index = dir.join("index.html");
        let old = dir.join("old.rs");
        let same = dir.join("same.rs");
        let new = dir.join("new.rs");
        for path in [&index, &old, &same, &new] {
            fs::write(path, "x").unwrap();
        }
        let built = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        set_mtime(&index, built);
        set_mtime(&old, built - Duration::from_secs(60));
        set_mtime(&same, built);
        set_mtime(&new, built + Duration::from_secs(60));
        let stale = newer_than(&index, &[old, same, new.clone()]).unwrap();
        assert_eq!(stale, vec![new]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_dist_as_new_as_its_inputs_is_fresh() {
        let repo = repo();
        let index = repo.join("frontend/dist/index.html");
        // A checkout that has not built the frontend yet: build.rs embeds nothing, and this
        // check has nothing to compare.
        if !index.is_file() {
            return;
        }
        let stale = newer_than(&index, &wasm_inputs(&repo).unwrap()).unwrap();
        assert!(
            stale.is_empty(),
            "frontend/dist is older than {}: run ./build.sh (or frontend/build.sh)",
            stale
                .iter()
                .map(|path| path
                    .strip_prefix(&repo)
                    .unwrap_or(path)
                    .display()
                    .to_string())
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
}
