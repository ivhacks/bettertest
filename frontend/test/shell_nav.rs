// Drives the frontend in a browser: the shell (navigation, history, the bytes on the wire), and the
// pipeline page (nothing scrolls sideways, grid cells answer like buttons). The browser runs in
// Playwright's own image, so this needs nothing from the machine but docker. It tests the frontend
// that frontend/build.sh built (./build.sh runs it), and fails saying so when that is missing or
// older than the frontend or shared. By hand, from the repo, once this test has built the image:
//   docker run --rm --init -v "$PWD:/repo:ro,z" -w /repo bettertest-test-playwright \
//     python3 frontend/test/shell.py    (or frontend/test/pipeline_page.py)

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

const PLAYWRIGHT: &str = include_str!("../../.bettertest/playwright.Dockerfile");

#[test]
fn shell_stays_across_navigation() {
    playwright("test/shell.py");
}

#[test]
fn pipeline_page_fits_and_its_cells_answer() {
    playwright("test/pipeline_page.py");
}

#[test]
fn header_icons_are_one_control_and_pages_come_back_at_once() {
    playwright("test/navigation.py");
}

#[test]
fn tap_targets_take_a_finger() {
    playwright("test/tap_targets.py");
}

#[test]
fn run_page_and_grid_fit_a_phone() {
    playwright("test/run_page.py");
}

#[test]
fn try_now_panel_follows_the_architecture() {
    playwright_at(&repo(), "/repo", "site/try_now.py");
}

#[test]
fn homepage_fits_a_phone() {
    playwright_at(&repo(), "/repo", "site/phone.py");
}

fn repo() -> String {
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .canonicalize()
        .expect("repo root");
    repo.to_str().expect("repo path").to_string()
}

/// Runs `script` of frontend/ in Playwright's image against the built frontend. The whole repo is
/// there: run_page.py draws its views with .bettertest/bettertest.py's own code.
fn playwright(script: &str) {
    playwright_at(&repo(), "/repo", &format!("frontend/{script}"));
}

/// `source` mounted at `workdir`, then `python3 script` there.
fn playwright_at(source: &str, workdir: &str, script: &str) {
    // The tests run in parallel; the first builds the image, the rest wait for it.
    static PREPARED: OnceLock<Result<(), String>> = OnceLock::new();
    if let Err(why) = PREPARED.get_or_init(prepare) {
        panic!("{why}");
    }
    let mount = format!("{source}:{workdir}:ro,z");
    let status = Command::new("docker")
        .args([
            "run",
            "--rm",
            "--init",
            "--volume",
            &mount,
            "--workdir",
            workdir,
        ])
        .args(["bettertest-test-playwright", "python3", script])
        .status()
        .expect("docker run");
    assert!(status.success(), "{script} failed (exit {status})");
}

/// Builds Playwright's image, once for all the tests.
fn prepare() -> Result<(), String> {
    require_docker();
    let mut build = Command::new("docker")
        .args([
            "buildx",
            "build",
            "--load",
            "--quiet",
            "--tag",
            "bettertest-test-playwright",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .map_err(|e| format!("docker buildx build: {e}"))?;
    build
        .stdin
        .take()
        .ok_or("docker buildx build has no stdin")?
        .write_all(PLAYWRIGHT.as_bytes())
        .map_err(|e| format!("write Dockerfile: {e}"))?;
    let built = build
        .wait()
        .map_err(|e| format!("docker buildx build: {e}"))?;
    if !built.success() {
        return Err(format!(
            "could not build the playwright image (exit {built})"
        ));
    }
    Ok(())
}

/// Docker is the one thing the tests need from the machine. Without it this fails saying so.
fn require_docker() {
    let info = Command::new("docker")
        .args(["info", "--format", "{{.ServerVersion}}"])
        .output();
    let why = match info {
        Ok(out) if out.status.success() => return,
        Ok(out) => String::from_utf8_lossy(&out.stderr).trim().to_string(),
        Err(e) => format!("could not run docker: {e}"),
    };
    panic!(
        "this test needs docker, the one thing the tests need from the machine: install it and \
         start its daemon, as the cloud VM's start script does. docker info said: {why}"
    );
}
