#!/usr/bin/env python3
"""A disabled task a normal run skipped, on its task page, in Chromium and WebKit:

- Play sits where the log would be, and Cancel Run is gone, even while the run is still going;
- Play is at least 44px on a phone and 24px with a mouse, and the page never scrolls sideways
  at 320, 390 and 1280px;
- clicking Play starts that task in place, in its own run: it asks to start that task, and the page
  stays on it;
- a page open since before Play follows the task as any other: Cancel Run while it runs, and once a
  cancel cut it short, its log and a Task button that restarts it, no Play;
- once that task has run, its page is a normal task page: logs, restart buttons, no Play;
- one Restart Task started that a cancel cut short is a normal page too, and its Task button
  starts it again;
- a running task that is not disabled still offers Cancel Run, and a skipped task that is not
  disabled still has no Play.

The boss is shell.py's stand-in. Like shell.py, it runs in Playwright's image (see shell_nav.rs).
"""

import json
import sys
import threading

import pipeline_page
import run_page
import shell

OFF = "d15ab1ed-0000-4000-8000-000000000001"
HOLD = "d15ab1ed-0000-4000-8000-000000000002"
KICKED = "d15ab1ed-0000-4000-8000-000000000011"
KICKED_HOLD = "d15ab1ed-0000-4000-8000-000000000012"
RAN = "d15ab1ed-0000-4000-8000-000000000021"
SKIPPED = "d15ab1ed-0000-4000-8000-000000000031"
CANCELLED = "d15ab1ed-0000-4000-8000-000000000041"
STOPPED = "d15ab1ed-0000-4000-8000-dddddddddddd"
PLAYED = "d15ab1ed-0000-4000-8000-000000000051"
OVER = "d15ab1ed-0000-4000-8000-eeeeeeeeeeee"
FIRST = "d15ab1ed-0000-4000-8000-aaaaaaaaaaaa"
SECOND = "d15ab1ed-0000-4000-8000-bbbbbbbbbbbb"
DONE = "d15ab1ed-0000-4000-8000-cccccccccccc"
WIDTHS = (320, 390, 1280)
FINGER = 44
POINTER = 24
SHOWN = ".page:not([hidden])"

def task_run(task_id, name, state, disabled=False):
    started = None if state in ("pending", "skipped") else 1_000
    ended = 2_000 if state in ("pass", "fail", "skipped") else None
    run = {
        "id": task_id,
        "name": name,
        "state": state,
        "started": started,
        "ended": ended,
        "carried_from": None,
        "tests": None,
    }
    if disabled:
        run["disabled"] = True
    return run


def run(run_id, state, off, hold):
    return {
        "id": run_id,
        "pipeline": "disabled",
        "state": state,
        "commit": None,
        "tasks": [off, hold],
    }


def snapshot(run, task, lines):
    return {
        "now": 10_000,
        "run": run,
        "carried_from": None,
        "log_deleted": None,
        "artifacts_deleted": None,
        "task": task["id"],
        "worker": None,
        "lines": lines,
        "artifacts": [],
        "failures": [],
        "playwright_trace": None,
    }


def skipped_off():
    off = task_run(OFF, "off", "skipped", disabled=True)
    hold = task_run(HOLD, "hold", "running")
    return snapshot(run(FIRST, "running", off, hold), off, [])


def running_hold():
    off = task_run(OFF, "off", "skipped", disabled=True)
    hold = task_run(HOLD, "hold", "running")
    return snapshot(
        run(FIRST, "running", off, hold),
        hold,
        [{"stream": "stdout", "line": "holding"}],
    )


# Restart Task started it: its run does not leave it out.
def kicked_off():
    off = task_run(KICKED, "off", "running")
    hold = task_run(KICKED_HOLD, "hold", "pending")
    return snapshot(
        run(SECOND, "running", off, hold),
        off,
        [{"stream": "stdout", "line": "starting off"}],
    )


def cancelled_off():
    off = task_run(CANCELLED, "off", "skipped")
    off["started"] = 1_000
    hold = task_run("d15ab1ed-0000-4000-8000-000000000042", "hold", "skipped")
    return snapshot(
        run(STOPPED, "fail", off, hold),
        off,
        [{"stream": "stdout", "line": "starting off"}],
    )


def skipped_hold():
    off = task_run(RAN, "off", "pass")
    hold = task_run(SKIPPED, "hold", "skipped")
    return snapshot(
        run(DONE, "fail", off, hold),
        hold,
        [],
    )


def ran_off():
    off = task_run(RAN, "off", "pass")
    hold = task_run("d15ab1ed-0000-4000-8000-000000000022", "hold", "pass")
    return snapshot(
        run(DONE, "pass", off, hold),
        off,
        [{"stream": "stdout", "line": "ran off"}],
    )


def over_run():
    """A finished run that left its disabled task out."""
    off = task_run(PLAYED, "off", "skipped", disabled=True)
    hold = task_run("d15ab1ed-0000-4000-8000-000000000052", "hold", "pass")
    return run(OVER, "pass", off, hold)


def played_events(played, cancelled):
    """What the boss says of PLAYED: it starts once `played` is set, and a cancel cuts it short once
    `cancelled` is."""
    about = {"pipeline": "disabled", "run": OVER, "task": PLAYED}

    def said(kind, fields):
        return json.dumps({"Event": {kind: fields}}).encode()

    played.wait()
    yield said("TaskState", {**about, "state": "pending", "at": 11_000})
    yield said("TaskStarted", {**about, "worker": "http://w:7358", "at": 12_000})
    yield said("Log", {"task": PLAYED, "line": {"stream": "stdout", "line": "starting off"}})
    cancelled.wait()
    yield said("TaskState", {**about, "state": "skipped", "at": 13_000})
    yield said("RunFinished", {"pipeline": "disabled", "run": OVER, "state": "fail"})


def kicked_run():
    off = task_run(KICKED, "off", "pending")
    hold = task_run(KICKED_HOLD, "hold", "pending")
    return run(SECOND, "running", off, hold)


SIDEWAYS = """() => {
    const found = [];
    for (const e of [document.scrollingElement, ...document.querySelectorAll('body *')]) {
        const scrolls = e === document.scrollingElement ||
            ['auto', 'scroll'].includes(getComputedStyle(e).overflowX);
        if (scrolls && e.scrollWidth > e.clientWidth) {
            found.push(`${e.tagName.toLowerCase()} scrolls sideways: ${e.scrollWidth}px in ${e.clientWidth}px`);
        }
    }
    return found;
}"""


def header_buttons(page):
    return page.locator(f"{SHOWN} header button:not(.icon)").all_inner_texts()


def play_box(page):
    return page.locator(f"{SHOWN} button.play").bounding_box()


def skipped_disabled_offers_play(browsers, base):
    failures = []
    for name, browser in browsers:
        for width in WIDTHS:
            touch = width < 1280
            context = browser.new_context(
                viewport={"width": width, "height": 800},
                is_mobile=touch,
                has_touch=touch,
            )
            page = context.new_page()
            pipeline_page.settle(page, f"{base}/task/{OFF}", "button.play")
            where = f"{name} {width}px"
            if page.locator(f"{SHOWN} .log").count():
                failures.append(f"{where}: a skipped disabled task still shows a log")
            if page.locator(f"{SHOWN} button.play").count() != 1:
                failures.append(f"{where}: no Play where the log would be")
            buttons = header_buttons(page)
            if "Cancel Run" in buttons:
                failures.append(f"{where}: Cancel Run on a skipped disabled task: {buttons}")
            if page.locator(f"{SHOWN} header .restart").count():
                failures.append(f"{where}: restart buttons while the run is still going")
            box = play_box(page)
            least = FINGER if touch else POINTER
            if not box or box["width"] < least or box["height"] < least:
                failures.append(f"{where}: Play is {box}, under {least}px")
            failures += [f"{where}: {m}" for m in page.evaluate(SIDEWAYS)]
            context.close()
    assert not failures, "\n".join(failures)


def play_starts_the_task_in_its_run(browser, base):
    page = browser.new_page(viewport={"width": 1280, "height": 800})
    asked = []

    started = {
        **run(FIRST, "running", task_run(OFF, "off", "pending", disabled=False), task_run(HOLD, "hold", "running")),
    }

    def start(route):
        asked.append(route.request.url)
        route.fulfill(status=200, content_type="application/json", body=json.dumps(started))

    page.route("**/api/start-task/**", start)
    page.route("**/api/restart/**", start)
    pipeline_page.settle(page, f"{base}/task/{OFF}", "button.play")
    with page.expect_response(lambda r: "/api/start-task/" in r.url or "/api/restart/" in r.url):
        page.locator("button.play").click()
    page.wait_for_timeout(500)
    failures = []
    if asked != [f"{base}/api/start-task/{OFF}"]:
        failures.append(f"Play asked {asked}")
    if not page.url.endswith(f"/task/{OFF}"):
        failures.append(f"Play left the task's page for {page.url}")
    page.close()
    assert not failures, "\n".join(failures)


def an_open_page_follows_the_task_it_played(browser, base):
    page = browser.new_page(viewport={"width": 1280, "height": 800})
    played, cancelled = threading.Event(), threading.Event()
    shell.TASK_EVENTS[PLAYED] = played_events(played, cancelled)
    asked = []

    def start(route):
        played.set()
        pending = {**over_run(), "state": "running"}
        pending["tasks"][0] = task_run(PLAYED, "off", "pending")
        route.fulfill(status=200, content_type="application/json", body=json.dumps(pending))

    def restart(route):
        asked.append(route.request.url)
        route.fulfill(status=200, content_type="application/json", body=json.dumps(kicked_run()))

    page.route("**/api/start-task/**", start)
    page.route("**/api/restart/**", restart)
    pipeline_page.settle(page, f"{base}/task/{PLAYED}", "button.play")
    page.locator("button.play").click()
    failures = []
    page.wait_for_selector(f"{SHOWN} .log:has-text('starting off')")
    if header_buttons(page) != ["Cancel Run"]:
        failures.append(f"while it runs: {header_buttons(page)}")
    cancelled.set()
    page.wait_for_selector(f"{SHOWN} header .state.cancelled")
    page.wait_for_selector(f"{SHOWN} header .restart")
    if page.locator("button.play").count():
        failures.append("Play again, on a task a cancel cut short")
    if page.locator(f"{SHOWN} .log").count() != 1:
        failures.append("its log is gone")
    page.locator(f"{SHOWN} header .restart button", has_text="Task").click()
    page.wait_for_timeout(500)
    if asked != [f"{base}/api/restart/{OVER}/off"]:
        failures.append(f"Task asked {asked}")
    page.close()
    assert not failures, "\n".join(failures)


def a_kicked_task_is_a_normal_page(browser, base):
    page = browser.new_page(viewport={"width": 1280, "height": 800})
    pipeline_page.settle(page, f"{base}/task/{RAN}", ".log")
    failures = []
    if page.locator("button.play").count():
        failures.append("Play on a disabled task that already ran")
    if "ran off" not in page.locator(f"{SHOWN} .log").inner_text():
        failures.append("the finished disabled task has no log")
    buttons = page.locator(f"{SHOWN} header .restart button").all_inner_texts()
    if buttons != ["Task", "Run"]:
        failures.append(f"restart buttons {buttons}")
    page.close()
    assert not failures, "\n".join(failures)


def a_cancelled_kicked_task_starts_again(browser, base):
    page = browser.new_page(viewport={"width": 1280, "height": 800})
    asked = []

    def restart(route):
        asked.append(route.request.url)
        route.fulfill(
            status=200,
            content_type="application/json",
            body=json.dumps(kicked_run()),
        )

    page.route("**/api/restart/**", restart)
    pipeline_page.settle(page, f"{base}/task/{CANCELLED}", ".log")
    failures = []
    if page.locator("button.play").count():
        failures.append("Play on a disabled task a cancel cut short")
    buttons = page.locator(f"{SHOWN} header .restart button").all_inner_texts()
    if buttons != ["Task", "Run"]:
        failures.append(f"restart buttons {buttons}")
    page.locator(f"{SHOWN} header .restart button", has_text="Task").click()
    page.wait_for_url(f"**/task/{KICKED}")
    if asked != [f"{base}/api/restart/{STOPPED}/off"]:
        failures.append(f"Task asked {asked}")
    page.close()
    assert not failures, "\n".join(failures)


def other_tasks_keep_their_controls(browser, base):
    page = browser.new_page(viewport={"width": 1280, "height": 800})
    failures = []
    pipeline_page.settle(page, f"{base}/task/{HOLD}", ".log")
    if page.locator("button.play").count():
        failures.append("Play on a running task that is not disabled")
    if "Cancel Run" not in header_buttons(page):
        failures.append("a running task lost Cancel Run")
    pipeline_page.settle(page, f"{base}/task/{run_page.WAITING}", ".log")
    if page.locator("button.play").count():
        failures.append("Play on a pending task")
    if "Cancel Run" not in header_buttons(page):
        failures.append("a pending task lost Cancel Run")
    pipeline_page.settle(page, f"{base}/task/{SKIPPED}", f"{SHOWN} header")
    if page.locator("button.play").count():
        failures.append("Play on a skipped task that is not disabled")
    if page.locator(f"{SHOWN} .log").count() != 1:
        failures.append("a skipped task that is not disabled has no log")
    page.close()
    assert not failures, "\n".join(failures)


def main():
    shell.require_fresh_dist()
    shell.PIPELINES["selftest"] = shell.part("Pipeline", run_page.body())
    shell.TASKS[OFF] = shell.snapshot(skipped_off())
    shell.TASKS[HOLD] = shell.snapshot(running_hold())
    shell.TASKS[KICKED] = shell.snapshot(kicked_off())
    shell.TASKS[RAN] = shell.snapshot(ran_off())
    shell.TASKS[CANCELLED] = shell.snapshot(cancelled_off())
    shell.TASKS[PLAYED] = shell.snapshot(snapshot(over_run(), over_run()["tasks"][0], []))
    shell.TASKS[SKIPPED] = shell.snapshot(skipped_hold())
    shell.TASKS[run_page.WAITING] = shell.snapshot(run_page.waiting_task())
    server, base = shell.start_server()
    from playwright.sync_api import sync_playwright

    failed = 0
    try:
        with sync_playwright() as playwright:
            chromium = playwright.chromium.launch(
                args=["--no-sandbox", "--disable-dev-shm-usage"]
            )
            webkit = playwright.webkit.launch()
            browsers = [("chromium", chromium), ("webkit", webkit)]
            tests = [
                (skipped_disabled_offers_play, browsers),
                (play_starts_the_task_in_its_run, chromium),
                (an_open_page_follows_the_task_it_played, chromium),
                (a_kicked_task_is_a_normal_page, chromium),
                (a_cancelled_kicked_task_starts_again, chromium),
                (other_tasks_keep_their_controls, chromium),
            ]
            for test, engine in tests:
                try:
                    test(engine, base)
                    print(f"PASS {test.__name__}")
                except AssertionError as error:
                    failed += 1
                    print(f"FAIL {test.__name__}\n{error}")
            webkit.close()
            chromium.close()
    finally:
        server.shutdown()
    if failed:
        sys.exit(1)


if __name__ == "__main__":
    main()
