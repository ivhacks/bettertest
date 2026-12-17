"""The pipeline page in a browser, with a pipeline of 41 stages (the last of them one task wide)
and a dozen tabs:

- at 320, 375, 390, 768, 1024 and 1440px, neither the page nor anything on it scrolls sideways or reaches
  past the screen, the grid and a run's results alike, and every stage name shows whole and clear
  of its neighbours', or is hidden because its stage is narrower than a line;
- on a phone (320 to 390px), where the 41 stages do not fit across a finger each, the grid shows
  no stage names and one cell a run, linking its results; from 768px it shows every stage;
- a skipped task's cell is no link and does not answer the pointer;
- every other run cell lights up when hovered, turns white when pressed and fades back once
  released, like a button (brand guide, "Hover, press, release");
- in a stage with gaps between its tasks, each task is a cell of its own, and hovering or pressing
  one lights it alone, however alike its neighbours;
- run ids are muted text, not link-colored;
- a pipeline of six stages with no runs yet shows its stage names at 320px, where runs would be one
  cell each; at 1280px a long stage name tilts by the angle that keeps it inside the grid's right
  edge, counted past the gaps between the stages after it;
- switching to a big-ish pipeline (5 stages of 10 tasks, 50 runs: 2 500 cells) draws all its runs
  within SWITCH_MS of the tab's click.
- scrolled down the grid, a run's results and a task's page open at their top, as does a task's
  page from a run's results scrolled down, and going back shows each page scrolled as it was
  left, in Chromium and WebKit, at 320, 390 and 1280px;
- a live change shows within LIVE_MS, and one that comes in the second after it shows at that
  second's end: redraws wait for each other, and none is dropped;
- once the page has loaded every pipeline behind the first, a tab paints its pipeline in the next
  frame and fetches nothing;
- a pipeline's grid stays once shown: going back to its tab shows the same rows, restyling none of
  them (SQLite's 50 runs of 1,521 tasks took 0.7 s to draw again on every switch);
- a failure among 1,520 tasks, each column under a pixel, is 10px wide or more at 1280px, over its
  neighbours, and takes the pointer, which its tooltip names (the 12/16 SQLite run showed one as a
  line under a pixel, and another not at all);
- SQLite's grid, 50 runs of 1,521 tasks, shows again from its tab in under twice the time big_ish's
  does on the same machine, its rows a few elements a stage (each cell an element, it took 3.6
  times as long);
- switching tabs, and going back and forward, never paints an intermediate frame: the grid does
  not empty, "Loading…" never shows, and the other pipeline is not shown half-drawn. The first
  switch is to a pipeline the stand-in holds back, so the wait is real. Chromium (on a CPU slowed
  20 times) and WebKit, at 390 and 1280.

The boss is shell.py's stand-in: frontend/dist, plus this pipeline's snapshot. Like shell.py, it
runs in Playwright's image (see shell_nav.rs, which runs both in cargo test).
"""

import json
import os
import re
import sys
import threading

import shell

STAGES = 41
# The run that fails, fails here, so the stages after it are skipped.
FAILS_AT = 30
WIDTHS = [320, 375, 390, 768, 1024, 1440]
MUTED = "rgb(138, 138, 138)"
# How many runs the boss puts in a pipeline's snapshot.
RECENT_RUNS = 50
WHITE = "rgb(255, 255, 255)"


def tasks_in(stage):
    # Stage 7 has too many tasks to name; the rest have one to four.
    return 150 if stage == 7 else 1 + stage % 4


def task_run(run, stage, task, state):
    over = state in ("pass", "fail")
    return {
        "id": f"{run:08x}-0000-4000-8{stage:03x}-{task:012x}",
        "name": f"check_{task}",
        "state": state,
        "started": None if state in ("pending", "skipped") else 1_000,
        "ended": 2_500 if over else None,
        "carried_from": None,
        "tests": None,
    }


def run(number, state, state_of):
    stages = [
        {
            "name": stage_name(s),
            "tasks": [
                task_run(number, s, t, state_of(s, t)) for t in range(tasks_in(s))
            ],
        }
        for s in range(STAGES)
    ]
    return {
        "id": run_id(number),
        "pipeline": "many_stages",
        "state": state,
        "commit": None,
        "stages": stages,
    }


def run_id(number):
    return f"6dfde{number:x}00-0000-4000-8000-000000000000"


def stage_name(stage):
    return f"VerifyEverythingInStep{stage:02}"


def failing(stage, task):
    if stage < FAILS_AT:
        return "pass"
    if stage == FAILS_AT:
        return "fail" if task == 0 else "pass"
    return "skipped"


def running(stage, task):
    return "pass" if stage < 5 else "running" if stage == 5 else "pending"


def body():
    task = {
        "worker": "http://worker:7358",
        "labels": [],
        "image": None,
        "vm": None,
        "arch": None,
        "timeout": None,
        "sandbox": None,
        "needs": [],
        "secrets": [],
    }
    stages = [
        {
            "name": stage_name(s),
            "sandbox": None,
            "tasks": [{"name": f"check_{t}", **task} for t in range(tasks_in(s))],
        }
        for s in range(STAGES)
    ]
    return {
        "name": "many_stages",
        "pipelines": ["many_stages", "big_ish"] + [f"another_pipeline_{n}" for n in range(10)],
        "pipeline": {"Ok": {"stages": stages, "sandboxes": {}}},
        "runs": [
            run(3, "running", running),
            run(2, "fail", failing),
            run(1, "pass", lambda s, t: "pass"),
        ],
    }


SIDEWAYS = """() => {
    const problems = [];
    const page = document.scrollingElement;
    const width = page.clientWidth;
    const name = e => e.tagName.toLowerCase() + (e.className ? '.' + e.className : '');
    if (page.scrollWidth > width) {
        problems.push(`the page is ${page.scrollWidth}px wide`);
    }
    for (const e of document.querySelectorAll('body *')) {
        const style = getComputedStyle(e);
        const scrolls = style.overflowX === 'auto' || style.overflowX === 'scroll';
        if (scrolls && e.scrollWidth > e.clientWidth) {
            problems.push(`${name(e)} scrolls sideways: ${e.scrollWidth}px in ${e.clientWidth}px`);
        }
        const box = e.getBoundingClientRect();
        const shown = style.visibility !== 'hidden' && box.width > 0;
        if (shown && (box.left < -0.5 || box.right > width + 0.5)) {
            problems.push(`${name(e)} reaches ${box.left.toFixed(1)}..${box.right.toFixed(1)}px`);
        }
    }
    // A name's line, 1.2em of the grid's font: a phone hides the task names, and may hide all.
    const line = 1.2 * parseFloat(getComputedStyle(document.querySelector('.grid') || document.body).fontSize);
    let before = null;
    for (const stage of document.querySelectorAll('.grid .stage span')) {
        if (stage.scrollWidth > stage.clientWidth || getComputedStyle(stage).textOverflow !== 'clip') {
            problems.push(`stage ${stage.textContent} is cut off`);
        }
        const width = stage.offsetWidth;
        if (!width) {
            if (stage.parentElement.getBoundingClientRect().width >= line) {
                problems.push(`stage ${stage.textContent} hides its name, which has room`);
            }
            continue;
        }
        // Each name, tilted up by `angle` about its bottom left corner, starts `start` px across.
        const [a, b] = new DOMMatrix(getComputedStyle(stage).transform).toFloat64Array();
        const angle = Math.atan2(-b, a);
        const start = stage.getBoundingClientRect().left + line * Math.sin(angle);
        // Parallel neighbours are apart when they are a line apart across, or one ends before the next
        // starts along them. A phone's names wrapped onto another line have no neighbour before them.
        const top = stage.parentElement.getBoundingClientRect().top;
        if (before && Math.abs(top - before.top) < 1) {
            const apart = start - before.start;
            if (apart * Math.sin(angle) < line - 0.5 && apart * Math.cos(angle) < before.width - 0.5) {
                problems.push(`stage ${stage.textContent} overlaps ${before.name}`);
            }
        }
        before = {start, width, top, name: stage.textContent};
    }
    return problems;
}"""


# From the tab's click to every run's row painted: the page's work once the snapshot is in (the
# stand-in boss answers at once). The quickest of a few, so a busy machine cannot fail it.
SWITCH_MS = 200
BIG_STAGES, BIG_TASKS, BIG_RUNS = 5, 10, 50


def big_ish():
    task = {"worker": None, "labels": ["x86"], "image": None, "vm": None, "arch": None,
            "timeout": None, "sandbox": None, "needs": [], "secrets": []}
    stages = [
        {"name": f"Step{s}", "sandbox": None,
         "tasks": [{"name": f"job_{s}_{t}", **task} for t in range(BIG_TASKS)]}
        for s in range(BIG_STAGES)
    ]
    runs = [
        {
            "id": f"{r:08x}-1111-4000-8000-000000000000",
            "pipeline": "big_ish",
            "state": "pass",
            "commit": None,
            "stages": [
                {"name": f"Step{s}",
                 "tasks": [{"id": f"{r:08x}-0000-4000-8{s:03x}-{t:012x}", "name": f"job_{s}_{t}",
                            "state": "fail" if (r + t) % 7 == 0 else "pass",
                            "started": 1_000 + r,
                            "ended": 2_500 + r * t} for t in range(BIG_TASKS)]}
                for s in range(BIG_STAGES)
            ],
        }
        for r in range(BIG_RUNS)
    ]
    return {
        "name": "big_ish",
        "pipelines": ["many_stages", "big_ish"] + [f"another_pipeline_{n}" for n in range(10)],
        "pipeline": {"Ok": {"stages": stages, "sandboxes": {}}},
        "runs": runs,
    }


SWITCH = """(name) => new Promise(done => {
    const start = performance.now();
    [...document.querySelectorAll('.tab')].find(a => a.textContent === name).click();
    const drawn = () => {
        // The grid on screen: every pipeline shown keeps its own, hidden behind it.
        const rows = document.querySelectorAll('main:not([hidden]) > .grid > :not(.head, style)');
        // A row ends in its cell for a phone too narrow for its stages, then, if it failed, the name of
        // what failed.
        // A stage's cell each, whose links stand for its tasks.
        const cells = document.querySelectorAll('main:not([hidden]) > .grid [aria-colspan]');
        if (rows.length === %d && cells.length === %d) {
            requestAnimationFrame(() => done(performance.now() - start));
        } else if (performance.now() - start > 5000) {
            done(`not drawn after 5s: ${rows.length} rows, ${cells.length} cells`);
        } else {
            requestAnimationFrame(drawn);
        }
    };
    drawn();
})""" % (BIG_RUNS, BIG_RUNS * BIG_STAGES)


def switching_pipelines_draws_at_once(browser, base):
    page = browser.new_page(viewport={"width": 1440, "height": 900})
    try:
        page.goto(f"{base}/pipeline/many_stages")
        page.wait_for_selector(".grid .cell")
        took = []
        for _ in range(5):
            took.append(page.evaluate(SWITCH, "big_ish"))
            assert not isinstance(took[-1], str), took[-1]
            page.locator(".tab", has_text="many_stages").click()
            # Stage 7 is wide enough at any width to show its name.
            page.wait_for_selector(".grid .stage >> text=VerifyEverythingInStep07")
        print(f"switching to big_ish took {[round(t) for t in took]} ms")
        assert min(took) < SWITCH_MS, f"switching to big_ish took {min(took):.0f} ms at best"
    finally:
        page.close()


# Keeps the stream of every pipeline at window.__btStream, so a test can hand the page live events.
STREAM = """(() => {
    const Original = window.EventSource;
    window.EventSource = class extends Original {
        constructor(url, options) {
            super(url, options);
            if (new URL(url, location).pathname === '/api/events') {
                window.__btStream = this;
            }
        }
    };
})()"""

# Has stage 5's two running tasks of run 3 pass, one, then the other once the first shows: when each
# showed, in ms from the first event.
LIVE = """([run, ids]) => new Promise(done => {
    const pass = (task) => window.__btStream.dispatchEvent(new MessageEvent('message', {
        data: JSON.stringify({Event: {TaskState: {pipeline: 'many_stages', run, task, state: 'pass', at: 3000}}}),
    }));
    // How many of the stage's two tasks still run: the columns its running cells span (one each,
    // where the stage is not dense).
    const running = () => [...[...document.querySelectorAll('.grid [role=row]')]
        .find(row => row.querySelector(`.run a[href$="${run}"]`))
        .querySelectorAll('[aria-colspan]')[5].querySelectorAll('.cell.running')]
        .reduce((n, cell) => n + Number(cell.style.getPropertyValue('--span') || 1), 0);
    const passed = (task) => running() === (task === ids[0] ? 1 : 0);
    const start = performance.now();
    const seen = {};
    pass(ids[0]);
    const look = () => {
        const now = performance.now() - start;
        if (seen.first === undefined && passed(ids[0])) {
            seen.first = now;
            pass(ids[1]);
        }
        if (seen.first !== undefined && passed(ids[1])) {
            seen.second = now;
        }
        if (seen.second !== undefined || now > 3000) {
            done(seen);
        } else {
            requestAnimationFrame(look);
        }
    };
    requestAnimationFrame(look);
})"""

# A live change on a quiet pipeline (a new run, a task ending, a cancelled run) shows within this.
LIVE_MS = 300


def live_changes_show_at_once_then_wait_a_second(browser, base):
    page = browser.new_page(viewport={"width": 1440, "height": 900})
    try:
        page.add_init_script(STREAM)
        page.goto(f"{base}/pipeline/many_stages")
        page.wait_for_selector(".grid .cell.running")
        ids = [task_run(3, 5, t, "running")["id"] for t in range(2)]
        seen = page.evaluate(LIVE, [run_id(3), ids])
        print(f"live changes showed after {seen} ms")
        assert seen.get("first", LIVE_MS) < LIVE_MS, f"the first change showed after {seen}"
        assert "second" in seen, f"the change that came while waiting never showed: {seen}"
        # Held to the end of the second the first opened, then drawn: never dropped.
        held = seen["second"] - seen["first"]
        assert 800 < held < 1600, f"the second change showed {held:.0f} ms after the first"
    finally:
        page.close()


# Sets window.__btLoaded once the stream of every pipeline has handed the page each one's snapshot,
# and the app has read them all. The app reads a snapshot part only once the one before it painted
# (a frame, then a turn: `painted` in main.rs), so that is a frame and a turn for each part that came
# so far, and one more. A timeout after the last part's message alone came before the app read it,
# now and then, and the switch to it found it not loaded.
LOADED = """(() => {
    const Original = window.EventSource;
    window.EventSource = class extends Original {
        constructor(url, options) {
            super(url, options);
            if (new URL(url, location).pathname === '/api/events') {
                let parts = 0;
                let snapshots = 0;
                const painted = (n) => requestAnimationFrame(() => setTimeout(() => {
                    if (n > 0) painted(n - 1); else window.__btLoaded = true;
                }));
                this.addEventListener('message', (e) => {
                    const message = JSON.parse(e.data);
                    parts += 'Snapshot' in message;
                    const snapshot = message.Snapshot?.Pipeline;
                    if (snapshot && ++snapshots === snapshot.pipelines.length) painted(parts);
                });
            }
        }
    };
})()"""

# Clicks pipeline `name`'s tab, then looks at every frame until its grid shows: which frame that was,
# and what it showed.
SWITCH_FRAMES = """(name) => new Promise(done => {
    [...document.querySelectorAll('nav.tabs a.tab')].find(a => a.textContent === name).click();
    let frames = 0;
    const look = () => {
        frames += 1;
        const current = document.querySelector('nav.tabs a.tab.current');
        const rows = [...document.querySelectorAll('main:not([hidden]) > .grid > :not(.head, style)')];
        if ((current && current.textContent === name && rows.length) || frames === 120) {
            done({
                frames,
                current: current && current.textContent,
                stage: document.querySelector('main:not([hidden]) > .grid .stage span')?.textContent,
                rows: rows.length,
                first: rows[0]?.querySelector('.run')?.textContent,
            });
        } else {
            requestAnimationFrame(look);
        }
    };
    requestAnimationFrame(look);
})"""


# The shown page's main, which scrolls: its scrollTop, and the link nearest the middle of what it
# shows that matches `links`.
SCROLLED = """(links) => {
    const main = document.querySelector('.page:not([hidden]) main:not([hidden])');
    const box = main.getBoundingClientRect();
    const middle = box.top + box.height / 2;
    const near = (a) => Math.abs(a.getBoundingClientRect().top - middle);
    const link = [...main.querySelectorAll(links)].filter(a => a.checkVisibility())
        .sort((a, b) => near(a) - near(b))[0];
    return { top: main.scrollTop, href: link && link.getAttribute('href') };
}"""

# Scrolls the shown page's main two thirds of the way down.
SCROLL_DOWN = """() => {
    const main = document.querySelector('.page:not([hidden]) main:not([hidden])');
    main.scrollTop = (main.scrollHeight - main.clientHeight) * 2 / 3;
}"""

RUN_LINK = ".run a"
TASK_LINK = "a[href^='/task/']"


def scrolled_down(page, links):
    """Scrolls the page shown, then says where to and which link of `links` is in the middle."""
    page.evaluate(SCROLL_DOWN)
    page.wait_for_timeout(100)
    return page.evaluate(SCROLLED, links)


def open_link(page, href, shows):
    """Clicks the link to `href` and waits for `shows` to show. A cell that stands for tasks alike
    opens the one under the pointer, so the task is the one it links once pointed at."""
    link = page.locator(f"main a[href='{href}']:visible").first.element_handle()
    link.hover()
    href = link.get_attribute("href")
    if href.startswith("/task/"):
        # The task page's own snapshot: a log long enough to scroll.
        task = href.removeprefix("/task/")
        shell.TASKS[task] = shell.snapshot({
            **shell.task_body(task, "job", "big_ish"),
            "lines": [{"stream": "stdout", "line": f"line {n}"} for n in range(200)],
        })
    link.click()
    page.wait_for_function(f"() => [...document.querySelectorAll('{shows}')].some(e => e.checkVisibility())")
    page.wait_for_timeout(100)


def a_page_opens_at_its_top(chromium, webkit, base):
    """Scrolled down the grid, a run's results and a task's page open at their top; scrolled down a
    run's results, a task's page does too; going back shows each page scrolled as it was left.
    Opened from a grid scrolled 1,200 to 2,100px down, a run's results started that far down too
    (the 12/15 verification of #107): they scrolled in the grid's main."""
    failures = []
    for browser_name, browser in (("chromium", chromium), ("webkit", webkit)):
        for width in (320, 390, 1280):
            for path in (
                [(RUN_LINK, ".results td"), (TASK_LINK, ".log")],
                [(TASK_LINK, ".log")],
            ):
                context = browser.new_context(viewport={"width": width, "height": 700})
                page = context.new_page()
                at = f"{browser_name} {width}px"
                try:
                    page.goto(f"{base}/pipeline/big_ish")
                    page.wait_for_selector(".grid .run a")
                    page.wait_for_timeout(300)
                    left = []
                    for links, shows in path:
                        was = scrolled_down(page, links)
                        if not was["href"]:
                            # A phone too narrow for the stages shows a cell a run, no task's.
                            break
                        at += f" {was['top']}px down, then {was['href']}"
                        if was["top"] < 300:
                            failures.append(f"{at}: scrolled only {was['top']}px")
                        left.append(was["top"])
                        open_link(page, was["href"], shows)
                        opened = page.evaluate(SCROLLED, links)["top"]
                        if opened != 0:
                            failures.append(f"{at}: opened {opened}px down, not at its top")
                    for top in reversed(left):
                        page.go_back()
                        page.wait_for_timeout(200)
                        back = page.evaluate(SCROLLED, "a")["top"]
                        if back != top:
                            failures.append(f"{at}, back to {page.url}: {back}px down, not {top}px")
                finally:
                    context.close()
    assert not failures, "\n".join(failures)


def loaded_tabs_switch_from_memory(browser, base):
    """Once the page has loaded every pipeline behind the first, a tab paints its pipeline in the
    next frame and asks the network for nothing, whether it has shown that pipeline before (its
    layout kept) or not (measured first). Under load too: a Yew that yields to the browser once it
    has worked 16 ms painted the old grid between those steps."""
    from playwright.sync_api import TimeoutError as PlaywrightTimeout

    context = browser.new_context(viewport={"width": 1440, "height": 900})
    context.add_init_script(LOADED)
    page = context.new_page()
    fetched = []
    page.on("request", lambda request: fetched.append(request.url))
    try:
        page.goto(f"{base}/pipeline/many_stages")
        page.wait_for_selector(".grid .cell")
        try:
            page.wait_for_function("() => window.__btLoaded === true", timeout=5000)
        except PlaywrightTimeout:
            # The switches below say what that costs.
            print("  the page loaded no other pipeline in the background")
        page.evaluate("document.fonts.ready")
        big_first = big_ish()["runs"][0]["id"][:6]
        many_first = body()["runs"][0]["id"][:6]
        for name, stage, rows, first in [
            ("big_ish", "Step0", BIG_RUNS, big_first),
            ("many_stages", stage_name(0), 3, many_first),
            ("big_ish", "Step0", BIG_RUNS, big_first),
        ]:
            fetched.clear()
            shown = page.evaluate(SWITCH_FRAMES, name)
            page.wait_for_timeout(300)
            print(f"  -> {name}: {shown}, fetched {fetched}")
            assert not fetched, f"switching to {name} fetched {fetched}"
            want = {"frames": 1, "current": name, "stage": stage, "rows": rows, "first": first}
            assert shown == want, f"switching to {name} showed {shown}, not {want}"
            assert page.url.endswith(f"/pipeline/{name}"), page.url
    finally:
        context.close()


def restyled(trace):
    """The elements a Chromium trace restyled and the layout objects it laid out again, on the
    page's main thread."""
    events = json.loads(trace)["traceEvents"]
    main = {e["tid"] for e in events if e.get("name") == "thread_name" and e["args"].get("name") == "CrRendererMain"}
    ours = [e for e in events if e.get("tid") in main]
    styled = sum(e["args"].get("elementCount", 0) for e in ours if e["name"] == "UpdateLayoutTree")
    laid = sum(e["args"].get("beginData", {}).get("dirtyObjects", 0) for e in ours if e["name"] == "Layout")
    return styled, laid


ICON = """(title) => new Promise(done => {
    [...document.querySelectorAll('header a.icon')].find(a => a.title === title && a.checkVisibility()).click();
    requestAnimationFrame(() => setTimeout(done, 0));
})"""


EVERY_RUN = """() => {
    const ids = [...document.querySelectorAll('.page:not([hidden]) .grid .run a')];
    const last = ids[ids.length - 1];
    last.scrollIntoView({block: 'end'});
    const box = last.getBoundingClientRect();
    const hit = document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2);
    return [ids.filter(a => a.checkVisibility({visibilityProperty: true})).length, hit === last];
}"""


def showing_the_grid_restyles_none_of_it(browser, base):
    """A page left keeps its style and layout (content-visibility: hidden), and a hidden grid's rows
    are laid out as they go in, so showing big_ish's grid of 2,500 cells, the first time from a
    task page, the workers page or a run's results, or again, only paints it: Chromium's trace
    counts the elements each switch restyles and the boxes it lays out again. Hidden with display:
    none, every switch restyled the whole grid and laid it all out (7.5 ms of the 12/14
    measurements' 9); with visibility: hidden besides, the first switch still restyled it all.
    Every run still shows, and the last, scrolled to, takes a click."""
    failures = []
    starts = [f"/task/{shell.TASK}", "/workers", f"/pipeline/big_ish?run={big_ish()['runs'][0]['id']}"]
    # The grid kept behind any other page is the first pipeline's.
    first, shell.FIRST = shell.FIRST, "big_ish"
    try:
        for start in starts:
            context = browser.new_context(viewport={"width": 1280, "height": 800})
            page = context.new_page()
            settle(page, base + start, ":is(.page, main)[hidden] a.cell", state="attached")
            for switch in ("first", "again"):
                browser.start_tracing(page=page, categories=["devtools.timeline"])
                page.evaluate(ICON, "Pipelines")
                styled, laid = restyled(browser.stop_tracing())
                if not page.url.endswith("/pipeline/big_ish"):
                    failures.append(f"from {start}, {switch}: Pipelines opened {page.url}")
                if styled > 50 or laid > 50:
                    failures.append(f"from {start}, {switch}: {styled} elements restyled, {laid} laid out")
                # Every run shows, and scrolled to, the last one takes a click.
                shown = page.evaluate(EVERY_RUN)
                if shown != [BIG_RUNS, True]:
                    failures.append(f"from {start}, {switch}: runs shown, last one clickable: {shown}")
                page.evaluate(ICON, "Workers")
            context.close()
    finally:
        shell.FIRST = first
    assert not failures, "\n".join(failures)


KEPT = """() => {
    const grid = document.querySelector('.page:not([hidden]) main:not([hidden]) > .grid');
    const kept = grid.__kept === true;
    grid.__kept = true;
    return kept;
}"""


def a_tab_shown_before_keeps_its_grid(browser, base):
    """big_ish, then many_stages, then big_ish again: each grid shown again is the very element it
    was, and showing big_ish's restyles none of its 2,500 cells (many_stages' running cells pulse,
    which restyles them)."""
    page = browser.new_page(viewport={"width": 1440, "height": 900})
    failures = []
    try:
        page.goto(f"{base}/pipeline/many_stages")
        page.wait_for_selector(".grid .cell")
        assert page.evaluate(KEPT) is False
        page.evaluate(SWITCH_FRAMES, "big_ish")
        page.wait_for_timeout(300)
        assert page.evaluate(KEPT) is False
        for name in ("many_stages", "big_ish"):
            browser.start_tracing(page=page, categories=["devtools.timeline"])
            shown = page.evaluate(SWITCH_FRAMES, name)
            styled, laid = restyled(browser.stop_tracing())
            print(f"  back to {name}: {shown}, {styled} elements restyled, {laid} laid out")
            if shown["current"] != name or shown["frames"] != 1:
                failures.append(f"back to {name}: {shown}")
            if not page.evaluate(KEPT):
                failures.append(f"back to {name}, its grid was drawn anew")
            if name == "big_ish" and (styled > 50 or laid > 50):
                failures.append(f"back to {name}: {styled} elements restyled, {laid} laid out")
    finally:
        page.close()
    assert not failures, "\n".join(failures)


def sqlite_like(runs=3):
    """SQLite's pipeline as the 12/16 run had it: Build, then 1,520 scripts in Test. Three runs; the
    newest failed two scripts, the one before passed. Older ones, up to `runs`, failed one each."""
    task = {"worker": None, "labels": ["x86"], "image": None, "vm": None, "arch": None,
            "timeout": None, "sandbox": None, "needs": [], "secrets": []}
    tests = [f"script{t}" for t in range(1520)]
    stages = [
        {"name": "Build", "sandbox": None, "tasks": [{"name": "testfixture", **task}]},
        {"name": "Test", "sandbox": None, "tasks": [{"name": name, **task} for name in tests]},
    ]

    def one_run(r, failed):
        def state(name):
            return "fail" if name in failed else "pass"

        return {
            "id": f"{r:08x}-2222-4000-8000-000000000000",
            "pipeline": "sqlite_like",
            "state": "fail" if failed else "pass",
            "commit": None,
            "stages": [
                {"name": "Build", "tasks": [
                    {"id": f"{r:08x}-0000-4000-8000-{0:012x}", "name": "testfixture", "state": "pass",
                     "started": 1_000, "ended": 2_000}]},
                {"name": "Test", "tasks": [
                    {"id": f"{r:08x}-0000-4000-8000-{t + 1:012x}", "name": name, "state": state(name),
                     "started": 2_000, "ended": 2_060} for t, name in enumerate(tests)]},
            ],
        }

    return {
        "name": "sqlite_like",
        "pipelines": ["sqlite_like"],
        "pipeline": {"Ok": {"stages": stages, "sandboxes": {}}},
        "runs": [one_run(3, {"script7", "script900"}), one_run(2, set()), one_run(1, {"script1519"})]
        + [one_run(r, {f"script{r * 37 % 1520}"}) for r in range(4, runs + 1)],
    }


FAILED_CELLS = """() => [...document.querySelectorAll('.page:not([hidden]) main:not([hidden]) .grid :not(.whole) > a.cell.fail')]
    .map(cell => {
        const box = cell.getBoundingClientRect();
        const hit = document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2);
        return {title: cell.title, width: box.width, color: getComputedStyle(cell).backgroundColor,
                hit: hit === cell, x: box.left + box.width / 2, y: box.top + box.height / 2};
    })"""


def a_failure_among_a_thousand_tasks_shows(browser, base):
    global_pipelines = shell.PIPELINES
    shell.PIPELINES = {"sqlite_like": shell.part("Pipeline", sqlite_like())}
    page = browser.new_page(viewport={"width": 1280, "height": 800})
    failures = []
    try:
        page.goto(f"{base}/pipeline/sqlite_like")
        page.wait_for_selector(".grid a.cell.fail")
        page.evaluate("document.fonts.ready")
        page.wait_for_timeout(200)
        column = page.evaluate("document.querySelector('.grid .task:not(.first) ~ .task').getBoundingClientRect().width")
        if column >= 1:
            failures.append(f"Test's columns are {column}px: the stage is not as dense as SQLite's")
        cells = page.evaluate(FAILED_CELLS)
        titles = [cell["title"] for cell in cells]
        if titles != ["script7: fail in 60ms", "script900: fail in 60ms", "script1519: fail in 60ms"]:
            failures.append(f"failed cells: {titles}")
        for cell in cells:
            if cell["width"] < 10:
                failures.append(f"{cell['title']} is {cell['width']:.2f}px wide")
            if not cell["hit"]:
                failures.append(f"{cell['title']} does not take the pointer at its middle")
        if cells:
            page.mouse.move(cells[0]["x"], cells[0]["y"])
            hovered = page.evaluate("document.querySelector('a.cell:hover')?.title")
            if hovered != cells[0]["title"]:
                failures.append(f"hovering {cells[0]['title']} hovers {hovered}")
    finally:
        page.close()
        shell.PIPELINES = global_pipelines
    assert not failures, "\n".join(failures)


# Clicks pipeline `name`'s tab and resolves, in ms, once its grid has painted: the frame after the
# one that shows it.
SHOW = """(name) => new Promise(done => {
    const start = performance.now();
    [...document.querySelectorAll('.page:not([hidden]) nav.tabs a.tab')].find(a => a.textContent === name).click();
    const look = () => {
        const current = document.querySelector('.page:not([hidden]) nav.tabs a.tab.current');
        const rows = document.querySelectorAll('main:not([hidden]) > .grid > :not(.head, style)');
        if (current && current.textContent === name && rows.length) {
            requestAnimationFrame(() => requestAnimationFrame(() => done(performance.now() - start)));
        } else {
            requestAnimationFrame(look);
        }
    };
    requestAnimationFrame(look);
})"""
# Showing SQLite's grid again may take at most this many times as long as showing big_ish's. Each
# cell an element, 76,000 of them took 3.6 times as long (110 ms against 30 at 1280px, nearly all of
# it painting them); a cell a stretch of tasks alike, 1.0 (both a frame and a bit).
SQLITE_SHOW_RATIO = 2.0


def sqlite_s_grid_shows_as_quickly_as_a_small_one(browser, base):
    """SQLite's grid, 50 runs of 1,521 tasks (76,050 cells), shows again from its tab about as quickly
    as big_ish's 2,500 cells: the quickest of 7 shows of each, taking turns on one page, so a busy
    or slow machine slows both alike. Its rows hold a cell a stretch of tasks alike, not one a task
    (155,000 elements, painted on every show)."""
    global_pipelines = shell.PIPELINES
    names = ["big_ish", "sqlite_like"]
    shell.PIPELINES = {
        "big_ish": shell.part("Pipeline", {**big_ish(), "pipelines": names}),
        "sqlite_like": shell.part("Pipeline", {**sqlite_like(RECENT_RUNS), "pipelines": names}),
    }
    context = browser.new_context(viewport={"width": 1280, "height": 800})
    context.add_init_script(LOADED)
    page = context.new_page()
    try:
        page.goto(f"{base}/pipeline/big_ish")
        page.wait_for_function("() => window.__btLoaded === true", timeout=60_000)
        page.evaluate("document.fonts.ready")
        # The first show lays the grid out; the ones timed only show it.
        page.evaluate(SHOW, "sqlite_like")
        elements = page.evaluate("document.querySelectorAll('main:not([hidden]) > .grid > :not(.head, style) *').length")
        times = {name: [] for name in names}
        for _ in range(7):
            for name in names:
                page.wait_for_timeout(100)
                times[name].append(page.evaluate(SHOW, name))
    finally:
        context.close()
        shell.PIPELINES = global_pipelines
    sqlite, small = min(times["sqlite_like"]), min(times["big_ish"])
    print(f"  SQLite's grid shows in {sqlite:.1f} ms, big_ish's in {small:.1f}: {sqlite / small:.2f} times; "
          f"its rows hold {elements} elements")
    failures = []
    if sqlite / small >= SQLITE_SHOW_RATIO:
        failures.append(
            f"SQLite's grid took {sqlite / small:.2f} times as long as big_ish's to show "
            f"({sorted(times['sqlite_like'])} ms against {sorted(times['big_ish'])})"
        )
    # A row: the run's id and its link; Build's cell and its link; Test's cell and the stretches
    # around and between its failures (at most two), the run's one cell and its link, and what failed.
    if elements > RECENT_RUNS * (2 + 2 + 1 + 5 + 2 + 1):
        failures.append(f"SQLite's rows hold {elements} elements")
    assert not failures, "\n".join(failures)


def settle(page, url, ready, state="visible"):
    page.goto(url)
    page.wait_for_selector(ready, state=state)
    page.evaluate("document.fonts.ready")
    # The grid measures its names after rendering, then renders again.
    page.wait_for_timeout(300)


# The stage names shown, the cells shown that each stand for a whole run and link its results, and
# the runs.
SHOWN = """() => {
    const shown = e => e.getClientRects().length > 0;
    const runs = [...document.querySelectorAll('.grid .run a')];
    const wholes = [...document.querySelectorAll('.grid .whole > .cell')].filter(shown)
        .filter(c => c.getAttribute('href') === c.closest('[role=row]').querySelector('.run a').getAttribute('href'));
    return [[...document.querySelectorAll('.grid .stage')].filter(shown).length, wholes.length, runs.length];
}"""


def nothing_scrolls_sideways(browser, base):
    failures = []
    for width in WIDTHS:
        phone = width < 768
        context = browser.new_context(
            viewport={"width": width, "height": 800}, is_mobile=phone, has_touch=phone
        )
        page = context.new_page()
        for path, ready in [
            ("/pipeline/many_stages", ".grid .run a"),
            (f"/pipeline/many_stages?run={run_id(2)}", ".results"),
        ]:
            settle(page, base + path, ready)
            failures += [f"{width}px {path}: {p}" for p in page.evaluate(SIDEWAYS)]
            if ready == ".grid .run a":
                stages = page.locator(".grid .stage").count()
                if stages != STAGES:
                    failures.append(
                        f"{width}px: {stages} stages in the grid, not {STAGES}"
                    )
                shown = page.evaluate(SHOWN)
                want = (0, 3, 3) if phone else (STAGES, 0, 3)
                if shown != list(want):
                    failures.append(
                        f"{width}px: {shown[0]} stage names, {shown[1]} cells for a run (of {shown[2]} runs), not {want}"
                    )
        context.close()
    assert not failures, "\n".join(failures)


# Six stages, too many for 320px, and no runs yet. The fifth stage's name is the longest by far, so
# the grid's right edge decides the angle at 1280px, and its room runs past one gap between stages.
EDGE_STAGES = ["Build", "Test", "Lint", "Pack", "Publish_" + "every_package_" * 5, "Ship"]


def edge_names(name="edge_names", stages=EDGE_STAGES):
    task = {"worker": None, "labels": ["x86"], "image": None, "vm": None, "arch": None,
            "timeout": None, "sandbox": None, "needs": [], "secrets": []}
    return {
        "name": name,
        "pipelines": ["many_stages", "big_ish", name],
        "pipeline": {"Ok": {"stages": [{"name": n, "sandbox": None, "tasks": [{"name": "t", **task}]}
                                       for n in stages], "sandboxes": {}}},
        "runs": [],
    }


# Pipelines yet to run with more stages than a phone fits on one line (11 at 320px, 14 at 390px,
# where one line of them left each a column too narrow to name), so their names wrap.
WRAPPED = [11, 14, STAGES]

# Each stage name's outline as drawn, tilted: the corners of its box before the transform, moved
# by it about its origin. Every name shown, inside the page, and no two crossing (by more than a
# hair: separating axes).
NAMES_CLEAR = """() => {
    const problems = [];
    const quads = [...document.querySelectorAll('.grid .stage span')].map(s => {
        const style = getComputedStyle(s);
        if (s.getClientRects().length === 0 || style.visibility !== 'visible') problems.push(`${s.textContent} hidden`);
        const m = new DOMMatrix(style.transform === 'none' ? undefined : style.transform);
        const [ox, oy] = style.transformOrigin.split(' ').map(parseFloat);
        const saved = s.style.transform;
        s.style.transform = 'none';
        const r = s.getBoundingClientRect();
        s.style.transform = saved;
        const at = (x, y) => {
            const p = m.transformPoint(new DOMPoint(x - r.left - ox, y - r.top - oy));
            return [p.x + r.left + ox, p.y + r.top + oy];
        };
        const quad = [at(r.left, r.top), at(r.right, r.top), at(r.right, r.bottom), at(r.left, r.bottom)];
        if (quad.some(([x]) => x < -0.5 || x > innerWidth + 0.5)) problems.push(`${s.textContent} past the page`);
        return [s.textContent, quad];
    });
    const crosses = (a, b) => [a, b].every(q => q.every((p, i) => {
        const n = q[(i + 1) % 4];
        const axis = [p[1] - n[1], n[0] - p[0]];
        const span = quad => quad.map(([x, y]) => x * axis[0] + y * axis[1]);
        const [sa, sb] = [span(a), span(b)];
        const len = Math.hypot(...axis);
        return Math.min(Math.max(...sa), Math.max(...sb)) - Math.max(Math.min(...sa), Math.min(...sb)) > 0.5 * len;
    }));
    quads.forEach(([na, a], i) => quads.slice(i + 1).forEach(([nb, b]) => {
        if (crosses(a, b)) problems.push(`${na} crosses ${nb}`);
    }));
    return problems;
}"""


# The angle the stage names lie at, and the one label_layout gives them: the steepest of the
# narrowest stage's (neighbours half a line clear) and each name's, to end 4px inside the grid's
# right edge, from where its stage starts; and that last again leaving out the gaps between
# stages, as summing their widths would.
TILT = """() => {
    const grid = document.querySelector('.grid').getBoundingClientRect();
    const spans = [...document.querySelectorAll('.grid .stage span')];
    const line = Math.max(...[...document.querySelectorAll('.grid .head span')].map(s => s.offsetHeight));
    const stages = spans.map(s => s.parentElement.getBoundingClientRect());
    const narrowest = Math.min(...stages.map(r => r.width));
    const deg = r => r * 180 / Math.PI;
    const acos = x => Math.acos(Math.min(1, Math.max(0, x)));
    let edge = 0, gapless = 0;
    spans.forEach((s, i) => {
        const after = stages.slice(i).reduce((sum, r) => sum + r.width, 0);
        edge = Math.max(edge, acos((grid.right - stages[i].left - 4) / s.offsetWidth));
        gapless = Math.max(gapless, acos((after - 4) / s.offsetWidth));
    });
    const spacing = Math.asin(Math.min(1, 1.5 * line / narrowest));
    const [a, b] = new DOMMatrix(getComputedStyle(spans[0]).transform).toFloat64Array();
    return {shown: deg(Math.atan2(-b, a)), edge: deg(Math.max(spacing, edge)),
            gapless: deg(Math.max(spacing, gapless)), spacing: deg(spacing)};
}"""


def names_wait_for_runs_and_stay_inside(browser, webkit, base):
    shell.PIPELINES["edge_names"] = shell.part("Pipeline", edge_names())
    for n in WRAPPED:
        shell.PIPELINES[f"wrapped_{n}"] = shell.part("Pipeline",
            edge_names(f"wrapped_{n}", [stage_name(s) for s in range(n)])
        )
    failures = []
    try:
        context = browser.new_context(viewport={"width": 1280, "height": 800})
        page = context.new_page()
        settle(page, base + "/pipeline/edge_names", ".grid .stage")
        tilt = page.evaluate(TILT)
        if tilt["edge"] - tilt["spacing"] < 1 or abs(tilt["edge"] - tilt["gapless"]) < 0.5:
            failures.append(f"1280px: the right edge does not decide the angle past a gap: {tilt}")
        if abs(tilt["shown"] - tilt["edge"]) > 0.01:
            failures.append(f"1280px: the names lie at {tilt['shown']:.2f}deg, not {tilt['edge']:.2f}: {tilt}")
        context.close()
        context = browser.new_context(
            viewport={"width": 320, "height": 800}, is_mobile=True, has_touch=True
        )
        page = context.new_page()
        # Rendered, shown or not: a blank grid is the failure to report.
        settle(page, base + "/pipeline/edge_names", ".grid .stage", "attached")
        shown = page.evaluate(SHOWN)
        if shown != [len(EDGE_STAGES), 0, 0]:
            failures.append(f"320px: {shown[0]} of {len(EDGE_STAGES)} stage names show with no runs")
        failures += [f"320px: {p}" for p in page.evaluate(SIDEWAYS)]
        context.close()
        for engine, b in (("chromium", browser), ("webkit", webkit)):
            for width in (320, 390):
                context = b.new_context(
                    viewport={"width": width, "height": 800}, is_mobile=True, has_touch=True
                )
                page = context.new_page()
                for n in WRAPPED:
                    where = f"{engine} {width}px, {n} stages"
                    settle(page, f"{base}/pipeline/wrapped_{n}", ".grid .stage", "attached")
                    shown = page.evaluate(SHOWN)
                    if shown != [n, 0, 0]:
                        failures.append(f"{where}: {shown[0]} of {n} stage names show with no runs")
                    failures += [f"{where}: {p}" for p in page.evaluate(NAMES_CLEAR)]
                    failures += [f"{where}: {p}" for p in page.evaluate(SIDEWAYS)]
                context.close()
    finally:
        del shell.PIPELINES["edge_names"]
        for n in WRAPPED:
            del shell.PIPELINES[f"wrapped_{n}"]
    assert not failures, "\n".join(failures)


# What a screen reader finds in the grid: (role, accessible name) of every element with a role, in
# order. Playwright's own reading of roles (ARIA's rules, as in its aria snapshots) in both engines.
ROLES = ("table", "row", "columnheader", "rowheader", "cell")


def roles_in(page):
    grid = page.locator(".page:not([hidden]) .grid")
    return {role: grid.get_by_role(role).count() for role in ROLES[1:]} | {
        "table": page.locator(".page:not([hidden]) main:not([hidden])").get_by_role("table").count()
    }


# How many columns the stage cells of each run's row span.
SPANS = """() => [...document.querySelectorAll('.page:not([hidden]) .grid > [role=row]:not(.head)')]
    .map(row => [...row.querySelectorAll('[aria-colspan]')].reduce((n, c) => n + Number(c.ariaColSpan), 0))"""


def the_grid_reads_as_a_table(browser, webkit, base):
    """The grid is divs laid out as a CSS grid; their ARIA roles make it the table it was: a row of
    stage names and one of task names, each a column header, then a row per run, its id the row's
    header and each stage a cell spanning its tasks' columns, their links inside. Counted against
    the data, in Chromium and WebKit,
    where every stage shows, where a phone shows a cell a stage (and what failed, under each row),
    and where it shows one a run."""
    many = sum(tasks_in(s) for s in range(STAGES))
    big = BIG_STAGES * BIG_TASKS
    # (pipeline, width, rows, column headers, row headers, cells, the run cells' names)
    cases = [
        ("many_stages", 1280, 2 + 3, 2 + STAGES + many, 3, 3 * STAGES, []),
        ("big_ish", 1280, 2 + BIG_RUNS, 2 + BIG_STAGES + big, BIG_RUNS, BIG_RUNS * BIG_STAGES, []),
        # One row of headers, the run's id and a stage each; every big_ish run failed somewhere.
        ("big_ish", 390, 1 + BIG_RUNS, 1 + BIG_STAGES, BIG_RUNS, BIG_RUNS * (BIG_STAGES + 1), []),
        # No headers; each run one cell, then what failed in the failed run.
        ("many_stages", 320, 3, 0, 3, 3 + 1, ["6dfde3 running", "6dfde2 fail", "6dfde1 pass"]),
    ]
    failures = []
    for engine, b in (("chromium", browser), ("webkit", webkit)):
        for pipeline, width, rows, columns, runs, cells, wholes in cases:
            context = b.new_context(viewport={"width": width, "height": 800})
            page = context.new_page()
            settle(page, f"{base}/pipeline/{pipeline}", ".grid .run a")
            want = {"table": 1, "row": rows, "columnheader": columns, "rowheader": runs, "cell": cells}
            got = roles_in(page)
            if got != want:
                failures.append(f"{engine} {pipeline} {width}px: {got}, not {want}")
            # Each row's stage cells span every task's column.
            spans = page.evaluate(SPANS)
            tasks = page.locator(".page:not([hidden]) .grid .task").count()
            if width == 1280 and spans != [tasks] * runs:
                failures.append(f"{engine} {pipeline} {width}px: rows span {spans} columns")
            named = page.locator(".grid .whole").get_by_role("link")
            names = [named.nth(n).evaluate("a => a.getAttribute('aria-label')") for n in range(named.count())]
            if names != wholes:
                failures.append(f"{engine} {pipeline} {width}px: the run cells are named {names}, not {wholes}")
            if pipeline == "many_stages" and width == 320:
                row = page.locator(".grid > :not(.head, style)").nth(1).aria_snapshot()
                want_row = (
                    '- row "6dfde2 6dfde2 fail VerifyEverythingInStep30.check_0":\n'
                    "  - rowheader \"6dfde2\":\n"
                    "    - link \"6dfde2\":\n"
                    f"      - /url: /pipeline/many_stages?run={run_id(2)}\n"
                    '  - cell "6dfde2 fail":\n'
                    '    - link "6dfde2 fail":\n'
                    f"      - /url: /pipeline/many_stages?run={run_id(2)}\n"
                    '  - cell "VerifyEverythingInStep30.check_0"'
                )
                if row != want_row:
                    failures.append(f"{engine} 320px: a failed run's row reads\n{row}\nnot\n{want_row}")
            context.close()
    assert not failures, "\n".join(failures)


def background(locator):
    return locator.evaluate("e => getComputedStyle(e).backgroundColor")


def cells_answer_like_buttons(browser, base):
    page = browser.new_page(
        viewport={"width": 1440, "height": 800}, color_scheme="dark"
    )
    settle(page, base + "/pipeline/many_stages", ".grid .cell")
    run_ids = page.locator(".grid .run a")
    assert run_ids.count() == 3
    color = run_ids.first.evaluate("e => getComputedStyle(e).color")
    assert color == MUTED, f"run id is {color}, not muted {MUTED}"

    # The skipped tasks' cells cover them all.
    skipped = page.locator(".cell.skipped")
    covered = skipped.evaluate_all("cells => cells.reduce((n, c) => n + Number(c.style.getPropertyValue('--span') || 1), 0)")
    want = sum(tasks_in(s) for s in range(FAILS_AT + 1, STAGES))
    assert covered == want, f"skipped cells cover {covered} tasks, not {want}"
    assert page.locator("a.cell.skipped").count() == 0, "a skipped cell is a link"
    cell = skipped.first
    cursor = cell.evaluate("e => getComputedStyle(e).cursor")
    assert cursor != "pointer", "a skipped cell shows the pointer cursor"
    still = background(cell)
    cell.hover()
    assert background(cell) == still, "a hovered skipped cell changes"
    page.mouse.down()
    assert background(cell) == still, "a pressed skipped cell changes"
    page.mouse.up()

    for state in ["pass", "fail", "running"]:
        link = page.locator(f"a.cell.{state}").first
        page.mouse.move(0, 0)
        rest = background(link)
        link.hover()
        lit = background(link)
        assert lit not in (rest, WHITE), f"a hovered {state} cell stays {rest}"
        page.mouse.down()
        pressed = background(link)
        assert pressed == WHITE, f"a pressed {state} cell is {pressed}, not white"
        # Dragged off before letting go, so the press opens nothing but still fades.
        page.mouse.move(0, 0)
        page.mouse.up()
        fade = link.evaluate(
            "e => e.classList.contains('released') && getComputedStyle(e).animationName"
        )
        # A running cell, its own link now, keeps pulsing as it fades.
        want = "released, pulse" if state == "running" else "released"
        assert fade == want, f"a released {state} cell does not fade back ({fade})"

    # A cell that stands for tasks alike in a dense stage (stage 7's 150) names, and opens, the one
    # under the pointer.
    alike = page.locator(".grid a.cell[data-task]").first
    first = int(alike.get_attribute("data-task"))
    span = int(alike.evaluate("e => e.style.getPropertyValue('--span')"))
    box = alike.bounding_box()
    for t in range(span):
        page.mouse.move(box["x"] + box["width"] * (t + 0.5) / span, box["y"] + box["height"] / 2)
        title = alike.get_attribute("title")
        assert title.startswith(f"check_{first + t}: "), f"the pointer on task {t} of {span} names {title}"
    page.close()


# Each cell of a stage's row by its task, with its background, and which cell an `a.cell:hover` or
# `:active` matches.
STAGE_CELLS = """([run, stage]) => {
    const row = [...document.querySelectorAll('.grid [role=row]')]
        .find(row => row.querySelector(`.run a[href$="${run}"]`));
    return [...row.querySelectorAll('[aria-colspan]')[stage].children].map(cell => ({
        title: cell.title,
        span: cell.style.getPropertyValue('--span') || null,
        color: getComputedStyle(cell).backgroundColor,
    }));
}"""


def hovering_a_task_highlights_only_that_task(browser, base):
    """In a stage with gaps between its tasks (big_ish's Step0 at 1920px, its ten tasks 30px
    wide or more), every task is a cell of its own: hovering or pressing one lights it alone, and
    moving off leaves it as it was. Before, tasks alike side by side were one cell in every stage,
    so hovering any but the first of a passed stage lit all the rest."""
    page = browser.new_page(viewport={"width": 1920, "height": 800}, color_scheme="dark")
    failures = []
    try:
        settle(page, base + "/pipeline/big_ish", ".grid .cell")
        page.mouse.move(0, 0)
        if page.locator(".grid .task.dense").count():
            failures.append("big_ish has a dense stage at 1920px")
        run, stage = f"{0:08x}-1111-4000-8000-000000000000", 0
        where = [run, stage]
        rest = page.evaluate(STAGE_CELLS, where)
        titles = [cell["title"].split(":")[0] for cell in rest]
        if titles != [f"job_0_{t}" for t in range(BIG_TASKS)] or any(cell["span"] for cell in rest):
            failures.append(f"Step0's {BIG_TASKS} tasks are cells {rest}")
        resting = [cell["color"] for cell in rest]
        row = page.locator(".grid [role=row]", has=page.locator(f'.run a[href$="{run}"]'))
        links = row.locator("[aria-colspan]").nth(stage).locator("a.cell")
        for t in range(min(BIG_TASKS, links.count())):
            links.nth(t).hover()
            hovered = [cell["color"] for cell in page.evaluate(STAGE_CELLS, where)]
            lit = [i for i, (now, was) in enumerate(zip(hovered, resting)) if now != was]
            if lit != [t]:
                failures.append(f"hovering job_0_{t} lights {lit}")
            page.mouse.down()
            pressed = [cell["color"] for cell in page.evaluate(STAGE_CELLS, where)]
            white = [i for i, color in enumerate(pressed) if color == WHITE]
            moved = [i for i, (now, was) in enumerate(zip(pressed, resting)) if i != t and now != was]
            if white != [t] or moved:
                failures.append(f"pressing job_0_{t} turns {white} white and changes {moved}")
            # Off the cell before letting go, so the press opens nothing; then it fades back.
            page.mouse.move(0, 0)
            page.mouse.up()
            page.wait_for_timeout(600)
            after = [cell["color"] for cell in page.evaluate(STAGE_CELLS, where)]
            if after != resting:
                failures.append(f"off job_0_{t}, the cells are {after}, not {resting}")
    finally:
        page.close()
    assert not failures, "\n".join(failures)


# Two pipelines a switch can be told apart by, even half-drawn: different stage names, task names
# and row counts. Short names, so measuring them does not tilt a header and move the grid.
# Pipedef tasks name labels only.
RED_STAGES = [("Red", ["build", "test"]), ("Rose", ["lint", "pack"])]
BLUE_STAGES = [("Blue", ["boot"]), ("Bay", ["probe"]), ("Bolt", ["ship"])]
TABS = ["red", "blue"]
# The stand-in holds back the other pipelines this long after the tab's click, inside the
# 500–1000ms the wait has to be real for.
HOLD = 0.8
# How many times slower than this machine Chromium runs the switches.
CPU_SLOWDOWN = 20


def flicker_pipeline(name, stages, runs):
    task_def = {
        "worker": None,
        "labels": ["x86"],
        "image": None,
        "vm": None,
        "arch": None,
        "timeout": None,
        "sandbox": None,
        "needs": [],
        "secrets": [],
    }
    pipe_stages = [
        {
            "name": stage,
            "sandbox": None,
            "tasks": [{"name": task, **task_def} for task in tasks],
        }
        for stage, tasks in stages
    ]

    def one_run(number):
        stages_out = []
        n = 0
        for stage, tasks in stages:
            row = []
            for task in tasks:
                row.append(
                    {
                        "id": f"{number:08x}-0000-4000-8{n:03x}-{number:012x}",
                        "name": task,
                        "state": "pass",
                        "started": 1_000,
                        "ended": 2_000,
                        "carried_from": None,
                        "tests": None,
                    }
                )
                n += 1
            stages_out.append({"name": stage, "tasks": row})
        # Run ids are uuids, so no two pipelines share one.
        return {
            "id": f"{number:08x}-{TABS.index(name) + 1:04x}-4000-8000-000000000000",
            "pipeline": name,
            "state": "pass",
            "commit": None,
            "stages": stages_out,
        }

    return {
        "name": name,
        "pipelines": TABS,
        "pipeline": {"Ok": {"stages": pipe_stages, "sandboxes": {}}},
        "runs": [one_run(n) for n in range(runs, 0, -1)],
    }


def expect(name, stages, runs):
    tasks = [task for _stage, tasks in stages for task in tasks]
    return {
        "current": name,
        "tabs": TABS,
        "stages": [stage for stage, _tasks in stages],
        "tasks": tasks,
        "rows": runs,
        # A stage's cell each, whose links stand for its tasks.
        "cells": runs * len(stages),
    }


RED = expect("red", RED_STAGES, 3)
BLUE = expect("blue", BLUE_STAGES, 1)

# Samples every mutation and every frame. `target` is the pipeline that must end up showing.
WATCH = r"""(target) => {
    if (window.__btStop) window.__btStop();
    const state = {
        samples: [], stop: false, done: false, target,
        stable: 0, t0: performance.now(), action: null,
    };
    window.__bt = state;
    // Not display: none, hidden, or in a page left (content-visibility: hidden), itself or above.
    const visible = (el) => el.checkVisibility({visibilityProperty: true});
    const rect = (el) => {
        if (!el) return null;
        const r = el.getBoundingClientRect();
        const round = (n) => Math.round(n * 100) / 100;
        return [round(r.x), round(r.y), round(r.width), round(r.height)];
    };
    const read = (why) => {
        const grids = [...document.querySelectorAll(".grid")].filter(visible);
        const grid = grids[0] || null;
        const tabs = [...document.querySelectorAll("nav.tabs a.tab")].filter(visible);
        const current = tabs.filter((t) => t.classList.contains("current")).map((t) => t.textContent);
        return {
            why,
            t: Math.round(performance.now() - state.t0),
            loading: [...document.querySelectorAll("main .empty")].some(visible),
            visibleGrids: grids.length,
            stages: grid ? [...grid.querySelectorAll(".stage span")].map((e) => e.textContent) : [],
            tasks: grid ? [...grid.querySelectorAll(".task span")].map((e) => e.textContent) : [],
            rows: grid ? grid.querySelectorAll(":scope > :not(.head, style)").length : 0,
            cells: grid ? grid.querySelectorAll("[aria-colspan], .failed").length : 0,
            tabs: tabs.map((t) => t.textContent),
            current: current.length === 1 ? current[0] : current.join(","),
            header: rect(document.querySelector("header")),
            grid: rect(grid),
        };
    };
    window.__btRead = () => read("now");
    const sample = (why) => {
        if (state.stop || state.samples.length > 4000) return;
        const row = read(why);
        state.samples.push(row);
        const want = state.target;
        const same = row.current === want.current && row.rows === want.rows && row.cells === want.cells
            && JSON.stringify(row.tabs) === JSON.stringify(want.tabs)
            && JSON.stringify(row.stages) === JSON.stringify(want.stages)
            && JSON.stringify(row.tasks) === JSON.stringify(want.tasks);
        state.stable = same ? state.stable + 1 : 0;
        if (why === "raf" && state.stable >= 3) state.done = true;
    };
    const obs = new MutationObserver(() => sample("mut"));
    obs.observe(document.body, { subtree: true, childList: true, attributes: true, characterData: true });
    const tick = () => {
        if (state.stop) return;
        sample("raf");
        requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
    window.__btStop = () => { state.stop = true; obs.disconnect(); };
}"""


def matches(sample, ident):
    box = sample["grid"]
    return (
        not sample["loading"]
        and sample["visibleGrids"] == 1
        and sample["current"] == ident["current"]
        and sample["tabs"] == ident["tabs"]
        and sample["stages"] == ident["stages"]
        and sample["tasks"] == ident["tasks"]
        and sample["rows"] == ident["rows"]
        and sample["cells"] == ident["cells"]
        and sample["header"] is not None
        and box is not None
        and box[2] > 20
        and box[3] > 20
    )


def jumped(a, b):
    if not a or not b:
        return True
    return any(abs(x - y) > 1 for x, y in zip(a, b))


def summarize(sample):
    return (
        f"t={sample['t']} {sample['why']} current={sample['current']!r} "
        f"stages={sample['stages']} tasks={sample['tasks']} "
        f"rows={sample['rows']} cells={sample['cells']} tabs={sample['tabs']} "
        f"grids={sample['visibleGrids']} loading={sample['loading']} "
        f"header={sample['header']} grid={sample['grid']}"
    )


def assert_no_flicker(samples, before, after, action_at, waits):
    bad = []
    seen_before = False
    seen_after = False
    identity = None
    header = None
    grid_box = None
    held = None
    for sample in samples:
        if sample["t"] < action_at:
            continue
        which = "before" if matches(sample, before) else "after" if matches(sample, after) else None
        problems = []
        if sample["loading"]:
            problems.append("Loading… is showing")
        if which is None:
            problems.append("not a complete pipeline")
        elif which == "before" and seen_after:
            problems.append("the old pipeline came back after the new one")
        if which == "before":
            seen_before = True
        if which == "after" and held is None:
            held = sample["t"] - action_at
            seen_after = True
        if which == "after":
            seen_after = True
        # The chrome does not move. The grid may change size only in the frame the pipeline does.
        if header is not None and jumped(header, sample["header"]):
            problems.append(f"header jumped {header} -> {sample['header']}")
        if which is not None and which == identity and grid_box is not None and jumped(grid_box, sample["grid"]):
            problems.append(f"grid jumped {grid_box} -> {sample['grid']}")
        if which is not None:
            identity = which
            grid_box = sample["grid"]
        if sample["header"] is not None:
            header = sample["header"]
        if problems:
            bad.append(f"{summarize(sample)} :: {', '.join(problems)}")
    assert not bad, f"{len(bad)} intermediate frame(s):\n" + "\n".join(bad[:12])
    assert seen_after, "the pipeline switched to never arrived"
    if waits:
        assert seen_before, "the switch never showed the pipeline it left"
        assert held is not None and held >= 500, (
            f"the new pipeline showed {held}ms after the switch; "
            f"its snapshot is held {int(HOLD * 1000)}ms, so this did not wait"
        )
    return held


def switch(page, how, name, before, after, shots, width):
    """`click` switches to a pipeline the page has not loaded yet, which the stand-in holds back
    for HOLD seconds; back and forward to ones it has shown already."""
    page.evaluate(WATCH, after)
    page.wait_for_timeout(50)
    action_at = page.evaluate(
        "() => { window.__bt.action = performance.now() - window.__bt.t0; return window.__bt.action; }"
    )
    waits = how == "click"
    if how == "click":
        page.locator("nav.tabs a.tab", has_text=re.compile(rf"^{re.escape(name)}$")).click()
        threading.Timer(HOLD, shell.RELEASED.set).start()
    elif how == "back":
        page.go_back(wait_until="commit")
    else:
        page.go_forward(wait_until="commit")
    # One frame while the snapshot is still held. Screenshot time itself is not part of the wait
    # the samples measure; the samples cover every mutation and frame until the new grid is up.
    if shots and how == "click":
        page.wait_for_timeout(250)
        page.screenshot(path=os.path.join(shots, f"mid-{width}.png"))
    page.wait_for_function("() => window.__bt.done", timeout=8000)
    samples = page.evaluate("() => window.__bt.samples")
    page.evaluate("() => window.__btStop()")
    assert page.url.endswith(f"/pipeline/{name}"), page.url
    held = assert_no_flicker(samples, before, after, action_at, waits)
    print(f"  {how} -> {name} held the previous pipeline {held}ms across {len(samples)} samples")


def switching_tabs_never_flickers(chromium, webkit, base):
    """Clicking a pipeline tab, and the browser's back and forward, paints no intermediate frame."""
    shell.PIPELINES["red"] = shell.part("Pipeline", flicker_pipeline("red", RED_STAGES, 3))
    shell.PIPELINES["blue"] = shell.part("Pipeline", flicker_pipeline("blue", BLUE_STAGES, 1))
    shots = os.environ.get("BT_SHOTS")
    try:
        for browser_name, browser in (("chromium", chromium), ("webkit", webkit)):
            for width, mobile in ((390, True), (1280, False)):
                context = browser.new_context(
                    viewport={"width": width, "height": 800},
                    is_mobile=mobile,
                    has_touch=mobile,
                )
                page = context.new_page()
                if browser_name == "chromium":
                    # Yew lets the browser paint once its work has taken 16ms. On a slow CPU every
                    # switch takes that long, so a frame painted half-done shows every time, not
                    # only when the machine happens to be busy.
                    cdp = context.new_cdp_session(page)
                    cdp.send("Emulation.setCPUThrottlingRate", {"rate": CPU_SLOWDOWN})
                try:
                    shell.RELEASED.clear()
                    page.goto(f"{base}/pipeline/red", wait_until="domcontentloaded")
                    page.wait_for_selector(".grid .cell")
                    page.evaluate("() => document.fonts.ready")
                    page.wait_for_timeout(300)
                    print(f"{browser_name} {width}px")
                    switch(page, "click", "blue", RED, BLUE, shots, width)
                    switch(page, "back", "red", BLUE, RED, None, width)
                    switch(page, "forward", "blue", RED, BLUE, None, width)
                finally:
                    context.close()
    finally:
        shell.RELEASED.set()


def main():
    # The browser side runs in Playwright's image, which has no trunk.
    if shell.dist_stale():
        raise SystemExit(
            "frontend/dist is missing or older than frontend/: run ./build.sh (or frontend/build.sh) first"
        )
    shell.PIPELINES["many_stages"] = shell.part("Pipeline", body())
    shell.PIPELINES["big_ish"] = shell.part("Pipeline", big_ish())
    server, base = shell.start_server()
    from playwright.sync_api import sync_playwright

    failed = 0
    try:
        with sync_playwright() as playwright:
            browser = playwright.chromium.launch(
                args=["--no-sandbox", "--disable-dev-shm-usage"]
            )
            webkit = playwright.webkit.launch()

            def tabs_never_flicker(browser, base):
                switching_tabs_never_flickers(browser, webkit, base)

            def names_wait_for_runs_and_stay_inside_both(browser, base):
                names_wait_for_runs_and_stay_inside(browser, webkit, base)

            def a_page_opens_at_its_top_in_both(browser, base):
                a_page_opens_at_its_top(browser, webkit, base)

            def the_grid_reads_as_a_table_in_both(browser, base):
                the_grid_reads_as_a_table(browser, webkit, base)

            tests = [
                a_page_opens_at_its_top_in_both,
                nothing_scrolls_sideways,
                names_wait_for_runs_and_stay_inside_both,
                the_grid_reads_as_a_table_in_both,
                showing_the_grid_restyles_none_of_it,
                cells_answer_like_buttons,
                hovering_a_task_highlights_only_that_task,
                switching_pipelines_draws_at_once,
                live_changes_show_at_once_then_wait_a_second,
                loaded_tabs_switch_from_memory,
                a_tab_shown_before_keeps_its_grid,
                a_failure_among_a_thousand_tasks_shows,
                sqlite_s_grid_shows_as_quickly_as_a_small_one,
                tabs_never_flicker,
            ]
            for test in tests:
                try:
                    test(browser, base)
                    print(f"PASS {test.__name__}")
                except AssertionError as error:
                    failed += 1
                    print(f"FAIL {test.__name__}\n{error}")
            webkit.close()
            browser.close()
    finally:
        server.shutdown()
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
