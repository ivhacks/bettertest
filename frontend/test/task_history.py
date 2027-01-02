#!/usr/bin/env python3
"""A task's history page, in Chromium and WebKit:

- a row a run, newest first: time taken, its state's word and color, run, commit, worker and start;
- the time taken is every row's first and biggest fact, at every width;
- a running task's counts up, whether it ran already or starts while the page is open, without a
  request, and stops once it is over;
- a click anywhere on a row opens that run's task page;
- a run that starts while the page is open joins at the top, and its row follows it;
- Older and Newest go through a history longer than a page;
- a task that has not run yet says so, and a pipeline or task there is none of too, asking once;
- a task's page links its history, and going there and back loads no document and posts nothing;
- at 320 to 1280px nothing scrolls sideways, is cut off or overlaps, and every row takes a finger;
- a row's swatch is a solid fill of its state's color, with no outline.

The boss is shell.py's stand-in. Like shell.py, it runs in Playwright's image (see shell_nav.rs).
"""

import json
import queue
import sys

import shell

PAGE = "/pipeline/app/task_history/unit"
SHOWN = ".page:not([hidden])"
WORKER = "http://ci-worker-03.lab.example.com:7358"
COMMIT = {"sha": "3fe66e3" + "0" * 33, "branch": "fix-the-flaky-artifact-mistakes-check"}
# The oldest run's task is the one shell.py has a page of.
STATES = ["running", "pass", "fail", "skipped", "cancelled", "pass"]
WORDS = ["running", "passed", "failed", "skipped", "cancelled", "passed"]
# How long each took: 1m 23s, but one that hung for a year, the widest there is.
TOOK = {"cancelled": 8759 * 3_600_000 + 59 * 60_000}
# The boss's clock as each page loads: run 20, the one running, started 42 s ago.
NOW = 1_767_001_242_000
COLORS = {
    "running": "rgb(44, 84, 192)",
    "pass": "rgb(40, 141, 96)",
    "fail": "rgb(241, 62, 28)",
    "skipped": "rgb(91, 90, 92)",
    "cancelled": "rgb(138, 68, 254)",
}


def run(n, state, task_id=None):
    """Run `n` with its task in `state`, as the grid names it: one cancelled is skipped, but started."""
    task = {
        "id": task_id or f"{n:08x}-7777-4000-8000-000000000001",
        "name": "unit",
        "state": "skipped" if state == "cancelled" else state,
        "started": None if state in ("pending", "skipped") else 1_767_000_000_000 + n * 60_000,
        "ended": None if state in ("pending", "running") else 1_767_000_000_000 + n * 60_000 + TOOK.get(state, 83_000),
        "worker": None if state in ("pending", "skipped") else WORKER,
        "carried_from": None,
    }
    return {
        "id": f"{n:06x}00-7777-4000-8000-000000000000",
        "pipeline": "app",
        "state": "running" if state in ("pending", "running") else "pass",
        "commit": COMMIT,
        "tasks": [task],
    }


def page_of(runs, task="unit", newest=True, older=False):
    return {
        "now": NOW,
        "pipeline": "app",
        "task": task,
        "newest": newest,
        "runs": runs,
        "older": older,
    }


def runs():
    states = list(enumerate(STATES))
    return [run(20 - n, s, shell.TASK if n == len(STATES) - 1 else None) for n, s in states]


def joining():
    """A run that starts while the page is open, among its tasks another, and passes."""
    started = run(30, "pending")
    unit = started["tasks"][0]
    other = {**unit, "id": "0000001e-7777-4000-8000-000000000002", "name": "lint"}
    about = {"pipeline": "app", "run": started["id"], "task": unit["id"]}
    at = NOW + 1_000
    events = [
        {"RunStarted": {**started, "tasks": [other, unit]}},
        {"TaskStarted": {**about, "worker": WORKER, "at": at}},
        {"TaskState": {**about, "state": "pass", "at": at + 42_000}},
    ]
    return [json.dumps({"Event": event}).encode() for event in events]


def starting():
    """The worker's clock has the waiting task running for a minute and more as the page hears of it."""
    waiting = run(30, "pending")
    about = {"pipeline": "app", "run": waiting["id"], "task": waiting["tasks"][0]["id"]}
    event = {"TaskStarted": {**about, "worker": WORKER, "at": NOW - 65_000}}
    return page_of([waiting]), [json.dumps({"Event": event}).encode()]


def histories():
    last = runs()[-1]["tasks"][0]["id"]
    return {
        f"/api{PAGE}/events": (page_of(runs(), older=True), []),
        f"/api{PAGE}/events?before={last}": (page_of([run(3, "fail")], newest=False), []),
        "/api/pipeline/app/task_history/starting/events": starting(),
        "/api/pipeline/app/task_history/new/events": (page_of([], task="new"), []),
    }


def opened(browser, url, ready, **options):
    page = browser.new_page(timezone_id="UTC", **options)
    page.set_default_timeout(10_000)
    page.goto(url)
    page.wait_for_selector(f"{SHOWN} {ready}")
    page.evaluate("document.fonts.ready")
    return page


def texts(page, row):
    return page.locator(f"{SHOWN} .history a").nth(row).locator("> *").all_inner_texts()


def rows_say_what_each_run_came_to(browser, base):
    page = opened(browser, base + PAGE, ".history a")
    rows = page.locator(f"{SHOWN} .history a")
    assert rows.count() == len(STATES), rows.count()
    assert [texts(page, n)[2] for n in range(len(STATES))] == WORDS
    got = texts(page, 1)
    expected = ["", "1m 23s", "passed", "000013", f"{COMMIT['branch']} @ 3fe66e3"]
    expected += ["ci-worker-03.lab.example.com:7358", "2025-12-29 09:39"]
    assert got == expected, got
    assert texts(page, 3)[1] == "–", texts(page, 3)
    assert texts(page, 3)[5:] == ["", ""], "a task that never ran says it did"
    for n, state in enumerate(STATES):
        css = rows.nth(n).locator(".cell").evaluate(
            "e => { const c = getComputedStyle(e);"
            " return [c.backgroundColor, c.outlineStyle, c.borderStyle, c.boxShadow]; }"
        )
        assert css == [COLORS[state], "none", "none", "none"], (state, css)
    page.close()


def a_click_anywhere_on_a_row_opens_its_log(browser, base):
    for across in (0.01, 0.5, 0.99):
        page = opened(browser, base + PAGE, ".history a")
        row = page.locator(f"{SHOWN} .history a").last
        row.scroll_into_view_if_needed()
        box = row.bounding_box()
        page.mouse.click(box["x"] + box["width"] * across, box["y"] + box["height"] / 2)
        page.wait_for_url(f"{base}/task/{shell.TASK}")
        page.wait_for_selector(f"{SHOWN} .log:has-text('shell-nav-marker')")
        page.close()


def a_new_run_joins_at_the_top(browser, base):
    # The boss says each thing once the page has shown the one before: on a timer, a slow page's
    # run had passed before the test looked for it pending.
    told = queue.Queue()
    events = iter(told.get, None)
    shell.HISTORIES["/api/pipeline/app/task_history/live/events"] = (page_of(runs()), events)
    page = opened(browser, base + "/pipeline/app/task_history/live", ".history a")
    first = f"{SHOWN} .history a:first-of-type"
    for word, event in zip(("pending", "running", "passed"), joining(), strict=True):
        told.put(event)
        page.wait_for_selector(f"{first}[href*='0000001e']:has-text('{word}')")
    told.put(None)
    assert texts(page, 0)[1:4] == ["42s", "passed", "00001e"], texts(page, 0)
    # Over, it counts no further.
    page.wait_for_timeout(1_500)
    assert texts(page, 0)[1] == "42s", texts(page, 0)
    assert page.locator(f"{SHOWN} .history a").count() == len(STATES) + 1
    page.close()


def seconds(text):
    """What "42s" and "1m 05s" say, in seconds."""
    return sum(int(part[:-1]) * {"m": 60, "s": 1}[part[-1]] for part in text.split())


def a_running_task_s_time_counts_up(browser, base):
    # From the boss's clock: 42 s before the page loaded, and 65 s before an event said so.
    for path, least in [(PAGE, 42), ("/pipeline/app/task_history/starting", 65)]:
        page = opened(browser, base + path, ".history a:first-of-type:has-text('running')")
        asked = []
        page.on("request", lambda r, asked=asked: asked.append(r.url))
        seen = []
        for _ in range(3):
            seen.append(seconds(texts(page, 0)[1]))
            # Two of the page's ticks, each up to a second behind the clock.
            page.wait_for_timeout(2_200)
        assert least <= seen[0] <= least + 8, (path, seen)
        assert seen[0] < seen[1] < seen[2] <= seen[0] + 8, (path, seen)
        assert not asked, f"{path} asked for {asked}"
        page.close()


def older_runs_are_a_page_away(browser, base):
    page = opened(browser, base + PAGE, ".history a")
    assert page.locator(f"{SHOWN} .older a").all_inner_texts() == ["Older"]
    page.locator(f"{SHOWN} .older a").click()
    page.wait_for_selector(f"{SHOWN} .history a[href*='00000003']")
    assert page.locator(f"{SHOWN} .history a").count() == 1
    assert page.locator(f"{SHOWN} .older a").all_inner_texts() == ["Newest"]
    page.locator(f"{SHOWN} .older a").click()
    page.wait_for_selector(f"{SHOWN} .history a[href='/task/{shell.TASK}']")
    assert page.url == base + PAGE
    page.close()


def nothing_to_show_says_so(browser, base):
    page = opened(browser, base + "/pipeline/app/task_history/new", ".empty:has-text('No runs yet')")
    assert page.locator(f"{SHOWN} .history, {SHOWN} .older a").count() == 0
    page.close()
    for path in ("/pipeline/app/task_history/typo", "/pipeline/typo/task_history/unit"):
        page = browser.new_page()
        asked = []
        page.on("request", lambda r, path=path: f"/api{path}" in r.url and asked.append(r.method))
        page.goto(base + path)
        page.wait_for_selector(f"{SHOWN} pre.notice")
        notice = page.inner_text(f"{SHOWN} pre.notice")
        assert notice == "There is no such pipeline or task.", (path, notice)
        # It would ask again after 2 s.
        page.wait_for_timeout(2_500)
        assert asked == ["GET", "HEAD"], (path, asked)
        page.locator(f"{SHOWN} main > a:has-text('Back to Pipelines')").click()
        page.wait_for_url(f"{base}/pipeline/{shell.FIRST}")
        page.close()


def a_task_s_page_links_its_history(browser, base):
    page = opened(browser, f"{base}/task/{shell.TASK}", ".log")
    asked = []
    page.on("request", lambda r: asked.append((r.method, r.resource_type)))
    page.locator(f"{SHOWN} header a:has-text('History')").click()
    page.wait_for_selector(f"{SHOWN} .history a")
    assert page.url == base + PAGE, page.url
    crumbs = page.locator(f"{SHOWN} header .context > :not(.actions)").all_inner_texts()
    assert crumbs == ["app", "unit", "History"], crumbs
    page.go_back()
    page.wait_for_selector(f"{SHOWN} .log:has-text('shell-nav-marker')")
    page.go_forward()
    page.wait_for_selector(f"{SHOWN} .history a")
    page.locator(f"{SHOWN} header a:has-text('app')").click()
    page.wait_for_selector(f"{SHOWN} .grid .run a")
    wrong = [a for a in asked if a[0] != "GET" or a[1] == "document"]
    assert not wrong, wrong
    page.close()


# What of the history does not fit: a time taken that does not stand out, a fact cut off, past the edge, over another, or in a row too
# short for a finger.
MISFITS = """(least) => {
    const found = [];
    const main = document.querySelector('.page:not([hidden]) main');
    // Every row's Started at one place, whatever its state's word.
    const starts = [...main.querySelectorAll('.history code:nth-child(7):not(:empty)')]
        .map(e => Math.round(e.getBoundingClientRect().left));
    if (new Set(starts).size !== 1) found.push(`starts stand at ${starts}`);
    for (const e of [document.documentElement, main]) {
        if (e.scrollWidth > e.clientWidth) found.push(`${e.tagName} scrolls sideways`);
    }
    // A failed row's swatch once took every tap on a tablet's screen, as its cell in the grid does
    // those beside it.
    const under = (x, y) => document.elementFromPoint(x, y);
    if (!under(0, 0).closest('header')) found.push(`a press on the header hits ${under(0, 0).className}`);
    for (const row of main.querySelectorAll('.history a')) {
        const box = row.getBoundingClientRect();
        const middle = [box.left + box.width / 2, box.top + box.height / 2];
        if (middle[1] < innerHeight && !row.contains(under(...middle))) {
            found.push(`a press on ${row.textContent} hits another`);
        }
        if (box.height < least) found.push(`a row ${box.height}px tall`);
        const [took, ...others] = [...row.children].slice(1).filter(e => e.textContent);
        const size = e => parseFloat(getComputedStyle(e).fontSize);
        const color = e => getComputedStyle(e).color;
        const start = took.getBoundingClientRect();
        if (!took.matches('.runtime') || color(took) !== color(document.body)) {
            found.push(`${took.textContent} is no time taken in the text's color`);
        }
        for (const other of others) {
            const r = other.getBoundingClientRect();
            if (r.left < start.right && r.top < start.bottom) found.push(`${other.textContent} comes first`);
            const facts = other.matches('code');
            if (size(took) < size(other) * (facts ? 1.8 : 1.3) || (facts && color(other) === color(took))) {
                found.push(`${other.textContent} stands out as much as ${took.textContent}`);
            }
        }
        const facts = [...row.children].map(e => {
            const range = document.createRange();
            range.selectNodeContents(e);
            const r = e.matches('.cell') ? e.getBoundingClientRect() : range.getBoundingClientRect();
            return [e.textContent, r];
        }).filter(([, r]) => r.width);
        facts.forEach(([text, r], i) => {
            if (r.left < box.left - 0.5 || r.right > box.right + 0.5) found.push(`${text} sticks out`);
            for (const [other, o] of facts.slice(i + 1)) {
                const apart = r.right <= o.left + 0.5 || o.right <= r.left + 0.5 ||
                    r.bottom <= o.top + 0.5 || o.bottom <= r.top + 0.5;
                if (!apart) found.push(`${text} overlaps ${other}`);
            }
        });
    }
    return found;
}"""


def it_fits_every_width(browser, base):
    failures = []
    for width, touch in [(320, True), (390, True), (641, True), (900, False), (1280, False)]:
        viewport = {"width": width, "height": 800}
        page = opened(
            browser, base + PAGE, ".history a", viewport=viewport, is_mobile=touch, has_touch=touch
        )
        # Off the rows, where Chromium's pointer may start: one under it lights up whole.
        page.mouse.move(0, 0)
        failures += [f"{width}px: {m}" for m in page.evaluate(MISFITS, 44 if touch else 24)]
        page.close()
    assert not failures, "\n".join(failures)


def main():
    shell.require_fresh_dist()
    shell.HISTORIES.update(histories())
    server, base = shell.start_server()
    from playwright.sync_api import sync_playwright

    tests = [
        rows_say_what_each_run_came_to,
        a_click_anywhere_on_a_row_opens_its_log,
        a_new_run_joins_at_the_top,
        a_running_task_s_time_counts_up,
        older_runs_are_a_page_away,
        nothing_to_show_says_so,
        a_task_s_page_links_its_history,
        it_fits_every_width,
    ]
    failed = 0
    with sync_playwright() as playwright:
        chromium = playwright.chromium.launch(args=["--no-sandbox", "--disable-dev-shm-usage"])
        for name, browser in [("chromium", chromium), ("webkit", playwright.webkit.launch())]:
            for test in tests:
                try:
                    test(browser, base)
                    print(f"PASS {name} {test.__name__}", flush=True)
                except Exception as error:
                    failed += 1
                    print(f"FAIL {name} {test.__name__}\n{error}", flush=True)
            browser.close()
    server.shutdown()
    if failed:
        sys.exit(1)


if __name__ == "__main__":
    main()
