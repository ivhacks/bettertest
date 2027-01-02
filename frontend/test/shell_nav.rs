// Tests of main.rs. Most drive the frontend in a browser: the shell (navigation, history, the bytes
// on the wire), and the pipeline page (nothing scrolls sideways, grid cells answer like buttons);
// `urls` tests the shell's logic that needs none. The browser runs in Playwright's own image, so
// this needs nothing from the machine but docker. It tests the frontend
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
fn a_task_s_history_lists_its_runs_and_opens_them() {
    playwright("test/task_history.py");
}

#[test]
fn run_page_and_grid_fit_a_phone() {
    playwright("test/run_page.py");
}

#[test]
fn run_graph_keeps_its_wires_titles_and_tasks_apart() {
    playwright("test/graph_page.py");
}

#[test]
fn workers_rows_keep_their_short_facts_whole() {
    playwright("test/workers_page.py");
}

#[test]
fn a_skipped_disabled_task_offers_play() {
    playwright("test/disabled_task.py");
}

#[test]
fn a_worker_s_terminal_opens_takes_keys_and_closes() {
    playwright("test/worker_terminal.py");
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

// The shell's own logic, without a browser: which page a url is, and where a browser goes
// instead of it.
mod urls {
    use crate::*;

    fn boot(role: Role, logged_in: bool) {
        let me = Me {
            name: "ada".into(),
            role,
            logged_in,
        };
        let boot = Boot {
            build: "b".into(),
            me,
            first: Some("app".into()),
            https: None,
            settings: None,
            artifact_port: 0,
        };
        BOOT.with(|cell| *cell.borrow_mut() = Some(boot));
    }

    #[test]
    fn a_url_s_kind_is_the_first_part_of_its_path() {
        assert_eq!(kind("/"), "");
        assert_eq!(kind("/?run=1"), "");
        assert_eq!(kind("/pipeline/app?run=1#log"), "pipeline");
        assert_eq!(kind("/task/1#x"), "task");
        assert_eq!(kind("/login?next=/workers"), "login");
        // Under a pipeline's path, but not in the place of its grid, which is kept.
        assert_eq!(
            kind("/pipeline/app/task_history/unit?before=1"),
            "task_history"
        );
        assert_eq!(kind("/login?next=/pipeline/app/task_history/unit"), "login");
        assert!(kept("/") && kept("/pipeline/app?run=1") && kept("/secrets"));
        assert!(!kept("/task/1") && !kept("/login"));
        assert!(!kept("/pipeline/app/task_history/unit"));
    }

    #[test]
    fn only_the_shell_s_own_pages_are_pages() {
        for url in [
            "/",
            "/pipeline/app",
            "/pipeline/app?run=1",
            "/pipeline/app/task_history/unit",
            "/pipeline/app/task_history/unit?before=1",
            "/task/1",
            "/workers",
            "/secrets",
        ] {
            assert!(page(url, true, true).is_some(), "{url}");
        }
        for url in [
            "",
            "/pipeline",
            "/pipeline/a/b",
            "/pipeline/a/task_history",
            "//elsewhere/x",
            "/api/run/1",
            "/workers/",
        ] {
            assert!(page(url, true, true).is_none(), "{url}");
        }
    }

    /// Locked out, every page waits behind the login page, which names it to come back to. Logged
    /// in, the login page sends the browser on, but only to one of the shell's own pages.
    #[test]
    fn a_browser_logs_in_first_and_comes_back_to_the_shell_alone() {
        boot(Role::None, false);
        assert_eq!(
            redirect("/workers").as_deref(),
            Some("/login?next=/workers")
        );
        assert_eq!(redirect("/login?next=/workers"), None);
        boot(Role::Read, false);
        assert_eq!(redirect("/workers"), None);
        assert_eq!(redirect("/login"), None, "logged out may still log in");
        boot(Role::Read, true);
        let on = |next: &str| redirect(&format!("/login?next={next}"));
        assert_eq!(on("/task/1").as_deref(), Some("/task/1"));
        assert_eq!(
            on("/pipeline/app?run=1").as_deref(),
            Some("/pipeline/app?run=1")
        );
        for elsewhere in [
            "//evil.example/x",
            "https://evil.example/",
            "/login",
            "/api/users",
            "",
        ] {
            assert_eq!(on(elsewhere).as_deref(), Some("/"), "{elsewhere}");
        }
        boot(Role::None, true);
        assert_eq!(
            redirect("/login?next=/workers"),
            None,
            "logged in, but may read nothing"
        );
    }

    /// A page that changes something loads again after each change. Two changes close together make
    /// two loads, whose replies can come either way round: only the newest one's shows.
    #[test]
    fn only_the_newest_load_shows() {
        let mut loads = Loads::default();
        let first = loads.ask();
        let second = loads.ask();
        assert!(loads.newest(second));
        assert!(!loads.newest(first), "an older reply coming last");
        let third = loads.ask();
        assert!(!loads.newest(second) && loads.newest(third));
    }

    /// A refusal with nothing said, from a proxy in front of the boss say, gives its status rather
    /// than a blank notice ("could not cancel the run: ").
    #[test]
    fn a_refusal_always_says_why() {
        let body = "run 1 is over".to_string();
        assert_eq!(refusal(409, "Conflict", body.clone()), body);
        assert_eq!(
            refusal(502, "Bad Gateway", String::new()),
            "502 Bad Gateway"
        );
        assert_eq!(refusal(502, "Bad Gateway", "\n".into()), "502 Bad Gateway");
        // HTTP/2 has no status text.
        assert_eq!(refusal(404, "", String::new()), "404");
    }
}

// How live changes wait to be drawn together, with a timer that only counts.
mod throttle {
    use crate::Throttle;
    use std::{cell::Cell, rc::Rc};

    // A window's timer: counts the windows opened, and those still open, which dropping ends.
    struct Timer(Rc<Cell<usize>>);

    impl Drop for Timer {
        fn drop(&mut self) {
            self.0.set(self.0.get() - 1);
        }
    }

    // The throttle, how many windows it opened, and how many are open.
    fn throttle() -> (Throttle<Timer>, Rc<Cell<usize>>, Rc<Cell<usize>>) {
        let (opened, open) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
        let (o, n) = (opened.clone(), open.clone());
        let throttle = Throttle::new(move || {
            o.set(o.get() + 1);
            n.set(n.get() + 1);
            Timer(n.clone())
        });
        (throttle, opened, open)
    }

    #[test]
    fn the_first_change_draws_at_once_and_the_rest_wait_for_the_window_s_end() {
        let (mut throttle, opened, open) = throttle();
        assert!(throttle.change(false), "the first in a while");
        assert_eq!((opened.get(), open.get()), (1, 1));
        // Fifty lines in the window: none draws.
        for _ in 0..50 {
            assert!(!throttle.change(false));
        }
        assert_eq!(opened.get(), 1, "one window for them all");
        // Its end draws them all, once, in a window of its own.
        assert!(throttle.over());
        assert_eq!((opened.get(), open.get()), (2, 1));
        // Nothing came in that one: its end draws nothing, and opens no other.
        assert!(!throttle.over());
        assert_eq!(open.get(), 0);
        assert!(throttle.change(false), "the first in a while again");
    }

    #[test]
    fn a_change_that_cannot_wait_draws_at_once_with_what_waited() {
        let (mut throttle, opened, _) = throttle();
        assert!(throttle.change(false));
        assert!(!throttle.change(false), "a line, waiting");
        // The task ended: drawn now, its last lines with it.
        assert!(throttle.change(true));
        // What waited is drawn: the window's end has nothing left to draw.
        assert!(!throttle.over());
        assert_eq!(opened.get(), 1);
    }

    #[test]
    fn a_page_that_goes_takes_its_window_with_it() {
        let (mut throttle, _, open) = throttle();
        throttle.change(false);
        throttle.change(false);
        // Hidden or shown again, the page draws anyway: nothing is left to draw at the end.
        throttle.cancel();
        assert_eq!(open.get(), 0, "cancelled");
        assert!(throttle.change(false), "the next change draws at once");
        // Unmounted, the page drops it, and its window with it.
        drop(throttle);
        assert_eq!(open.get(), 0, "dropped");
    }
}
