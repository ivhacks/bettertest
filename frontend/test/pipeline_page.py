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
- with a mouse a run's row is 24px tall, every cell and packed stage in it as tall;
- in a stage whose tasks are 24px wide or more, each task is a cell of its own, 24px square or
  wider, and hovering or pressing one lights it alone, however alike its neighbours;
- narrower, a stage packs (view::packing), whatever the width, resized or not: one link, the
  stage's width and 24px tall, its tasks tiles down each column in 1 to 12 rows, each tile as drawn
  no wider than it is tall (a square or taller, never a wide band) and a pixel wide or more, or
  past those a summary, a bar of each state as wide as its share; no pixel inside it is the page's
  black, and each tile shows its task's state where column order puts it;
- stages sit 4px apart, header and every row, whatever their width or how many tasks they hold
  (a tenth of a column, as it was, left packed stages a pixel apart);
- in dark and light, each state is drawn in its color on cells, tiles and summaries, a solid fill
  with no edge, outline or stroke: passed green and failed red as ever, queued (pending) light
  blue, running a deeper blue that pulses, disabled (skipped) black, a dark gray on the dark ground,
  3:1 from it and apart from a missing task's near-black; a phone's one cell a run is its worst
  task's;
- a packed stage takes the pointer across its whole rectangle, and lights up gently (a little white
  over its colors, no outline), presses and fades back whole;
- hovering it opens nothing; a right click opens a popup over it, in place of the browser's menu,
  which spans the window, flush against the stage on the side with more room (below near the top,
  above near the bottom), and shows its tasks side by side, each a link to its task 24px square or
  more, edge to edge with no gap, its name whole and inside its own box, every name at one angle:
  flat with room, upright packed tight. The task under the pointer lies under it; a column's left side is its top task, its right
  side its bottom one; over a summary's red, a failed task. Moving along the stage glides the tasks
  there (at once where motion is reduced); in the popup they hold still, and the wheel moves them
  along, as far as they reach; back on the stage they glide back under the pointer. The pointer
  goes from anywhere on the stage into it, straight or slanting, and it stays; clicking a task opens
  its page. It stays until Escape, a press elsewhere, a click on a stage or a right click on another
  stage, which moves it there; hovering another stage leaves it be. Each name is in its state's
  color (a disabled one black, or gray on the dark ground), and a running one's place is filled
  with running's blue, its name white on it, readable in dark and light, with
  nothing along its edge;
- clicking it opens the run's results at that stage, open and in view; each stage there closes and
  opens from its heading, its # link opens and goes to it, and a URL naming a stage opens there;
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
- a failure among 1,520 tasks, each column under a pixel, shows at 1280px as a red tile of its
  stage, 2px square or more, which the popup names where the pointer is over it (the 12/16 SQLite
  run showed one as a line under a pixel, and another not at all);
- SQLite's grid, 50 runs of 1,521 tasks, shows again from its tab in under twice the time big_ish's
  does on the same machine, its rows a few elements a stage (each cell an element, it took 3.6
  times as long);
- a URL naming a pipeline the boss lacks, opened cold, reached from another pipeline's grid or
  with ?run=, says so under the pipeline tabs, with no New Run and no "Loading…"; once a snapshot
  lists it, it shows, and once one no longer does, the notice is back; a boss with no pipelines
  says the same, with no tabs;
- switching tabs, and going back and forward, never paints an intermediate frame: the grid does
  not empty, "Loading…" never shows, and the other pipeline is not shown half-drawn. The first
  switch is to a pipeline the stand-in holds back, so the wait is real. Chromium (on a CPU slowed
  20 times) and WebKit, at 390 and 1280.

The boss is shell.py's stand-in: frontend/dist, plus this pipeline's snapshot. Like shell.py, it
runs in Playwright's image (see shell_nav.rs, which runs both in cargo test).
"""

import colorsys
import json
import math
import os
import re
import statistics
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
                            "state": "running" if (r, s, t) == (1, 1, 3)
                            else "fail" if (r + t) % 7 == 0 else "pass",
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
    // How many of the stage's two tasks still run: its running cells, or what its link says of a
    // packed stage's.
    const running = () => {
        const stage = [...document.querySelectorAll('.grid [role=row]')]
            .find(row => row.querySelector(`.run a[href$="${run}"]`))
            .querySelectorAll('[aria-colspan]')[5];
        const bar = stage.querySelector('a.bar');
        return bar ? Number(bar.ariaLabel.match(/(\\d+) running/)?.[1] ?? 0)
            : stage.querySelectorAll('.cell.running').length;
    };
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
        page.wait_for_selector(".grid .running >> visible=true")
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


def a_failure_among_a_thousand_tasks_shows(browser, base):
    """SQLite's Test, 1,520 tasks each column under a pixel at 1280px, is packed into tiles: one link
    to the stage in its run's results, on which each failed task's tile is red, 2px square or more,
    and the popup a right click opens names it with the pointer over it."""
    global_pipelines = shell.PIPELINES
    shell.PIPELINES = {"sqlite_like": shell.part("Pipeline", sqlite_like())}
    page = browser.new_page(viewport={"width": 1280, "height": 800}, color_scheme="dark")
    failures = []
    try:
        settle(page, f"{base}/pipeline/sqlite_like", ".grid a.bar")
        column = page.evaluate("document.querySelector('.grid .task:not(.first) ~ .task').getBoundingClientRect().width")
        if column >= 1:
            failures.append(f"Test's columns are {column}px: the stage is not as dense as SQLite's")
        test = page.evaluate(STAGES_OF, "00000003-2222-4000-8000-000000000000")[1]
        rows = packing(test["head"][2] - test["head"][0], 1520)
        if [link["href"] for link in test["links"]] != [
            "/pipeline/sqlite_like?run=00000003-2222-4000-8000-000000000000#stage-Test"
        ] or not isinstance(rows, int):
            failures.append(f"Test is {rows}, its links {test['links']}")
        else:
            middles = tile_middles(test["drawn"], 1520, rows)
            l, t, r, b = test["drawn"]
            size = ((r - l) / -(-1520 // rows), (b - t) / rows)
            if min(size) < 2:
                failures.append(f"a tile is {size}px")
            failed = [7, 900]
            page.mouse.move(0, 0)
            colors = pixels(page, [middles[script] for script in failed], [])["colors"]
            for script, color in zip(failed, colors):
                if any(abs(a - b) > 3 for a, b in zip(color, COLORS["fail"])):
                    failures.append(f"script{script}'s tile is {color}")
            page.mouse.click(*middles[failed[0]], button="right")
            for script in failed:
                # The pointer on its tile, toward the column's side its row is on.
                x, y = middles[script]
                column_left = l + (script // rows) * size[0]
                across = ((script % rows) + 0.5) / rows
                page.mouse.move(column_left + across * size[0], y)
                popup = page.evaluate(POPUP)
                if popup["at"] != f"script{script}" or "fail" not in popup["state"]:
                    failures.append(f"over script{script}'s tile the popup shows {popup['at']} ({popup['state']})")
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
# it painting them); a cell a stretch of tasks alike, 1.0 (both two frames and a bit).
SQLITE_SHOW_RATIO = 2.0


def sqlite_s_grid_shows_as_quickly_as_a_small_one(browser, base):
    """SQLite's grid, 50 runs of 1,521 tasks (76,050 cells), shows again from its tab about as quickly
    as big_ish's 2,500 cells: the median of 15 shows of each, taking turns on one page, so a busy or
    slow machine slows both alike. Its rows hold a rectangle a stretch of tasks alike, not an
    element a task (155,000 elements, painted on every show).

    Each is shown from the same grid, one with nothing running: what leaving a grid costs comes
    with the show after it, and leaving big_ish, whose packed stage has a running tile, takes
    Chromium a frame more; taken in turns, SQLite's show paid that, 1.5 times big_ish's. And the
    median, not the quickest: a show lasts whole frames from wherever in one its click lands, and
    the quickest of big_ish's 7 came out anywhere from 19 to 31 ms."""
    global_pipelines = shell.PIPELINES
    timed = ["big_ish", "sqlite_like"]
    names = timed + ["elsewhere"]
    big = big_ish()
    still = [run for run in big["runs"]
             if all(task["state"] != "running" for stage in run["stages"] for task in stage["tasks"])]
    shell.PIPELINES = {
        "big_ish": shell.part("Pipeline", {**big, "pipelines": names}),
        "sqlite_like": shell.part("Pipeline", {**sqlite_like(RECENT_RUNS), "pipelines": names}),
        "elsewhere": shell.part("Pipeline", {**big, "name": "elsewhere", "pipelines": names,
                                             "runs": still[:1]}),
    }
    context = browser.new_context(viewport={"width": 1280, "height": 800})
    context.add_init_script(LOADED)
    page = context.new_page()
    try:
        page.goto(f"{base}/pipeline/elsewhere")
        page.wait_for_function("() => window.__btLoaded === true", timeout=60_000)
        page.evaluate("document.fonts.ready")
        # The first show lays the grid out; the ones timed only show it.
        for name in timed:
            page.evaluate(SHOW, name)
        elements = page.evaluate("document.querySelectorAll('main:not([hidden]) > .grid > :not(.head, style) *').length")
        times = {name: [] for name in timed}
        for _ in range(15):
            for name in timed:
                page.evaluate(SHOW, "elsewhere")
                page.wait_for_timeout(100)
                times[name].append(page.evaluate(SHOW, name))
    finally:
        context.close()
        shell.PIPELINES = global_pipelines
    sqlite, small = statistics.median(times["sqlite_like"]), statistics.median(times["big_ish"])
    print(f"  SQLite's grid shows in {sqlite:.1f} ms, big_ish's in {small:.1f}: {sqlite / small:.2f} times; "
          f"its rows hold {elements} elements")
    failures = []
    if sqlite / small >= SQLITE_SHOW_RATIO:
        failures.append(
            f"SQLite's grid took {sqlite / small:.2f} times as long as big_ish's to show "
            f"({sorted(times['sqlite_like'])} ms against {sorted(times['big_ish'])})"
        )
    # A row: the run's id and its link; Build's cell and its link; Test's cell, its link, its drawing
    # and the rectangles of the stretches around and between its failures (at most two, so five
    # stretches of at most four rectangles), and the cell a phone shows; the run's one cell and its
    # link, and what failed.
    if elements > RECENT_RUNS * (2 + 2 + 1 + 1 + 1 + 5 * 4 + 1 + 2 + 1):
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


# The cells of stages that show a cell a task, not packed ones (whose own a phone shows alone).
CELLS = ".page:not([hidden]) main:not([hidden]) .grid [aria-colspan]:not(.packed) > .cell"


def cells_answer_like_buttons(browser, base):
    page = browser.new_page(
        viewport={"width": 1440, "height": 800}, color_scheme="dark"
    )
    settle(page, base + "/pipeline/many_stages", ".grid .cell")
    run_ids = page.locator(".grid .run a")
    assert run_ids.count() == 3
    color = run_ids.first.evaluate("e => getComputedStyle(e).color")
    assert color == MUTED, f"run id is {color}, not muted {MUTED}"

    # The skipped tasks: a cell each, or counted in their packed stage's link.
    covered = page.evaluate("""() => {
        const cells = document.querySelectorAll('%s.skipped').length;
        const packed = [...document.querySelectorAll('.page:not([hidden]) .grid a.bar')]
            .map(bar => Number(bar.ariaLabel.match(/(\\d+) skipped/)?.[1] ?? 0));
        return cells + packed.reduce((a, b) => a + b, 0);
    }""" % CELLS)
    want = sum(tasks_in(s) for s in range(FAILS_AT + 1, STAGES))
    assert covered == want, f"skipped cells cover {covered} tasks, not {want}"
    assert page.locator("a.cell.skipped").count() == 0, "a skipped cell is a link"
    cell = page.locator(f"{CELLS}.skipped").first
    cursor = cell.evaluate("e => getComputedStyle(e).cursor")
    assert cursor != "pointer", "a skipped cell shows the pointer cursor"
    still = background(cell)
    cell.hover()
    assert background(cell) == still, "a hovered skipped cell changes"
    page.mouse.down()
    assert background(cell) == still, "a pressed skipped cell changes"
    page.mouse.up()
    page.close()

    # big_ish at 1920px shows a cell a task, of every state but skipped.
    page = browser.new_page(
        viewport={"width": 1920, "height": 800}, color_scheme="dark"
    )
    settle(page, base + "/pipeline/big_ish", ".grid .cell")
    for state in ["pass", "fail", "running"]:
        link = page.locator(f"{CELLS}.{state}").first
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
    page.close()


# Each cell of a stage's row by its task, with its background, and which cell an `a.cell:hover` or
# `:active` matches.
STAGE_CELLS = """([run, stage]) => {
    const row = [...document.querySelectorAll('.grid [role=row]')]
        .find(row => row.querySelector(`.run a[href$="${run}"]`));
    return [...row.querySelectorAll('[aria-colspan]')[stage].children].map(cell => ({
        title: cell.title,
        box: [cell.getBoundingClientRect().width, cell.getBoundingClientRect().height],
        color: getComputedStyle(cell).backgroundColor,
    }));
}"""


def hovering_a_task_highlights_only_that_task(browser, base):
    """In a stage whose tasks are 24px wide or more (big_ish's Step0 at 1920px, its ten tasks 30px
    wide or more), every task is a cell of its own, 24px square or wider: hovering or pressing one
    lights it alone, and moving off leaves it as it was. Before, tasks alike side by side were one
    cell in every stage, so hovering any but the first of a passed stage lit all the rest."""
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
        if titles != [f"job_0_{t}" for t in range(BIG_TASKS)]:
            failures.append(f"Step0's {BIG_TASKS} tasks are cells {rest}")
        # Each its own target, 24px square or more.
        small = [cell["box"] for cell in rest if cell["box"][0] < TARGET - 0.5 or abs(cell["box"][1] - TARGET) > 0.5]
        if small:
            failures.append(f"Step0's cells are {small}px")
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


# A pipeline whose stages pack every way somewhere between 700 and 1920px: one task, which is its
# cell however narrow; a few, tiled in 1 to 3 rows; more, in more rows, down to 12 rows of tiles a
# pixel or two wide; and thousands, a summary. Run 2 has every state; run 1 passed. Both ran the
# pipedef as it is now, so packing tests measure the same columns as the header.
PACKED_STAGES = [("Lone", 1), ("Pair", 2), ("Six", 6), ("Forty", 40), ("Many", 150),
                 ("Thousand", 1000), ("Huge", 6000)]
PACKED_WIDTHS = [1920, 1600, 1280, 1024, 800, 700]
MOST_ROWS = 12
# The least a pointer may aim at, and a run's row's height.
TARGET = 24
# Long enough for the page to answer the pointer, with some to spare.
SETTLE_MS = 300


def packing(width, tasks):
    """view::packing, to hold the page to: "cells", a number of rows of tiles, or "summary": the
    most rows whose tiles are no wider than they are tall, unless they would be under a pixel wide."""
    if tasks <= 1 or width / tasks >= TARGET:
        return "cells"
    rows = next(r for r in range(min(MOST_ROWS, tasks), 0, -1) if width / -(-tasks // r) <= TARGET / r)
    if width / -(-tasks // rows) < 1:
        return "summary"
    return rows


def column_height(tasks, rows):
    return rows * max(1, tasks % rows)


def packed_state(t):
    for every, at, state in ((11, 3, "fail"), (13, 5, "running"), (7, 0, "pending"), (17, 9, "skipped")):
        if t % every == at:
            return state
    return "pass"


def packed_run_id(number):
    return f"{number:08x}-3333-4000-8000-000000000000"


def packed(suffix="", every=1):
    """The packed pipeline, the name of every `every`th task, from the first, ending in `suffix`."""
    task = {"worker": None, "labels": ["x86"], "image": None, "vm": None, "arch": None,
            "timeout": None, "sandbox": None, "needs": [], "secrets": []}
    stages = [
        {"name": name, "sandbox": None,
         "tasks": [{"name": named(name, t, suffix, every), **task} for t in range(n)]}
        for name, n in PACKED_STAGES
    ]

    def one_run(number, mixed):
        def state(t):
            return packed_state(t) if mixed else "pass"

        return {
            "id": packed_run_id(number),
            "pipeline": "packed",
            "state": "running" if mixed else "pass",
            "commit": None,
            "stages": [
                {"name": name, "tasks": [
                    {"id": f"{number:08x}-0000-4000-8{s:03x}-{t:012x}", "name": named(name, t, suffix, every),
                     "state": state(t), "started": None if state(t) in ("pending", "skipped") else 1_000,
                     "ended": 2_000 if state(t) in ("pass", "fail") else None}
                    for t in range(n)]}
                for s, (name, n) in enumerate(PACKED_STAGES)
            ],
        }

    return {
        "name": "packed",
        "pipelines": ["packed"],
        "pipeline": {"Ok": {"stages": stages, "sandboxes": {}}},
        "runs": [one_run(2, True), one_run(1, False)],
    }


def named(stage, t, suffix, every):
    """Task `t` of packed stage `stage`'s name: `suffix` on every `every`th."""
    return f"{stage.lower()}_{t}{suffix if t % every == 0 else ''}"


def packed_states(name, n):
    """Stage `name`'s states in the mixed run, in the pipedef's order."""
    return [packed_state(t) for t in range(n)]


# Each stage of run `run`'s row: the box that stage draws in (the header may name another pipedef),
# the links shown in it, and what its bar draws. Width is the stage as laid out, padding included,
# as measure_grid packs it.
STAGES_OF = """(run) => {
    const scope = '.page:not([hidden]) main:not([hidden]) .grid';
    const row = [...document.querySelectorAll(`${scope} > [role=row]`)]
        .find(row => row.querySelector(`.run a[href$="${run}"]`));
    const box = e => { const r = e.getBoundingClientRect(); return [r.left, r.top, r.right, r.bottom]; };
    return [...row.querySelectorAll('[aria-colspan]')].map(stage => {
        const bar = stage.querySelector('a.bar');
        const svg = bar?.querySelector('svg');
        const summary = bar?.querySelector('.summary');
        // A phone hides a packed stage's bar and, where the stage has no task to stand for it, all
        // of it: then the stage's own box.
        const shown = [...stage.children].filter(e => e.checkVisibility());
        const first = (shown[0] ?? stage).getBoundingClientRect();
        const last = (shown.at(-1) ?? stage).getBoundingClientRect();
        return {
            head: [first.left, first.top, last.right, last.bottom],
            links: [...stage.querySelectorAll('a')].filter(a => a.checkVisibility())
                .map(a => ({bar: a.matches('.bar'), box: box(a), href: a.getAttribute('href')})),
            drawn: bar ? box(bar.firstElementChild) : null,
            viewBox: svg?.getAttribute('viewBox') ?? null,
            rects: svg ? [...svg.querySelectorAll('rect')].map(r =>
                [r.getAttribute('class'), ...['x', 'y', 'width', 'height'].map(k => Number(r.getAttribute(k)))]) : [],
            summary: summary ? [...summary.children].map(i => [i.className, box(i)]) : null,
        };
    });
}"""


def tiled_states(rects, n, rows):
    """The state each task of a stage of `n` tiled in `rows` rows has, read back from the rectangles
    its bar draws: a whole column's task is `column_height / rows` units tall, the last column's
    share it. None where nothing is drawn."""
    height = column_height(n, rows)
    whole = n - n % rows
    states = [None] * n
    for state, x, y, w, h in rects:
        for column in range(int(x), int(x + w)):
            for unit in range(int(y), int(y + h)):
                if column * rows < whole:
                    t = column * rows + unit // (height // rows)
                else:
                    t = whole + unit // rows
                states[t] = state.split()[0]
    return states


def check_stage(where, name, n, stage, states):
    """What is wrong with how stage `name`, of `n` tasks, shows, against packing() of its width."""
    failures = []
    left, top, right, bottom = stage["head"]
    want = packing(right - left, n)
    links = stage["links"]
    if want == "cells":
        if any(link["bar"] for link in links):
            failures.append(f"{where} {name}: {right - left:.1f}px for {n}, packed, not a cell a task")
        for link in links:
            l, t, r, b = link["box"]
            if n > 1 and r - l < TARGET - 0.5 or abs(b - t - TARGET) > 0.5:
                failures.append(f"{where} {name}: a cell takes {r - l:.1f}x{b - t:.1f}px")
        return want, failures
    if [link["bar"] for link in links] != [True]:
        failures.append(f"{where} {name}: {want} for {right - left:.1f}px, but its links are {links}")
        return want, failures
    l, t, r, b = stage["drawn"]
    bl, bt, br, bb = links[0]["box"]
    # One rectangle across the whole stage, the row's height, past the gap before it. The stage's
    # box includes that gap (padding); the drawing starts after it.
    if l < left - 0.5 or abs(r - right) > 0.5 or abs(br - right) > 0.5 or bl > l + 0.5:
        failures.append(f"{where} {name}: draws {l:.1f}..{r:.1f}, the stage is {left:.1f}..{right:.1f}")
    if abs(b - t - TARGET) > 0.5 or abs(bb - bt - TARGET) > 0.5:
        failures.append(f"{where} {name}: {b - t:.1f}px tall")
    if want == "summary":
        sections = stage["summary"] or []
        drawn = [(cls, sr - sl) for cls, (sl, _, sr, _) in sections]
        edges = [l] + [sr for _, (_, _, sr, _) in sections]
        starts = [sl for _, (sl, _, _, _) in sections] + [r]
        if any(abs(a - b) > 0.05 for a, b in zip(edges, starts)):
            failures.append(f"{where} {name}: its summary leaves gaps: {sections}")
        order = ["pass", "running", "fail", "pending", "skipped", ""]
        counts = {state: [s or "" for s in states].count(state) for state in order}
        want_sections = [(state, counts[state]) for state in order if counts[state]]
        if [cls for cls, _ in drawn] != [state for state, _ in want_sections]:
            failures.append(f"{where} {name}: its summary is {drawn}")
        for (cls, width), (_, count) in zip(drawn, want_sections):
            share = (r - l) * count / n
            if width < 2 - 0.05 or width - max(share, 2) > 0.05 or share - width > 2 * len(drawn):
                failures.append(f"{where} {name}: {cls} is {width:.2f}px for {count} of {n}")
        return want, failures
    rows = want
    columns = -(-n // rows)
    if stage["viewBox"] != f"0 0 {columns} {column_height(n, rows)}":
        failures.append(f"{where} {name}: {stage['viewBox']} for {n} in {rows} rows")
    # Each tile, as drawn, no wider than it is tall (a whole column's: the last column's, fewer,
    # are taller), and a pixel wide or more.
    tile_width, tile_height = (r - l) / columns, (b - t) / rows
    if tile_width > tile_height + 0.01 or tile_width < 1 - 0.01:
        failures.append(f"{where} {name}: tiles {tile_width:.2f}px wide, {tile_height:.2f} tall")
    if len(stage["rects"]) > 4 * (len(set(map(str, states))) + n // 5):
        failures.append(f"{where} {name}: {len(stage['rects'])} rectangles for {n} tasks")
    drawn = tiled_states(stage["rects"], n, rows)
    want_states = [s if s != "pending" else s for s in states]
    if drawn != want_states:
        failures.append(f"{where} {name}: tiles read {drawn}, not {want_states}")
    return want, failures


def stages_pack_by_their_width(browser, base):
    """At each width from 1920 down to 700px, resizing the one page: each stage of each run shows
    as view::packing says of its width as the page lays it out. A cell each where each is 24px wide;
    else one link, the stage's width and the row's 24px tall, its tasks tiles in 1 to 12 rows, down
    the columns, as the run has them, each no wider than
    it is tall, or a summary, each state as wide as its share, edge to edge. Every way shows
    somewhere, one row and twelve included."""
    global_pipelines = shell.PIPELINES
    shell.PIPELINES = {"packed": shell.part("Pipeline", packed())}
    page = browser.new_page(viewport={"width": PACKED_WIDTHS[0], "height": 800})
    failures, seen = [], set()
    try:
        settle(page, f"{base}/pipeline/packed", ".grid .run a")
        for width in PACKED_WIDTHS:
            page.set_viewport_size({"width": width, "height": 800})
            page.wait_for_timeout(400)
            for number, mixed in ((2, True), (1, False)):
                stages = page.evaluate(STAGES_OF, packed_run_id(number))
                for (name, n), stage in zip(PACKED_STAGES, stages):
                    states = packed_states(name, n) if mixed else ["pass"] * n
                    want, wrong = check_stage(f"{width}px run {number}", name, n, stage, states)
                    seen.add(want)
                    failures += wrong
    finally:
        page.close()
        shell.PIPELINES = global_pipelines
    print(f"  stages packed as {sorted(seen, key=str)}")
    for way in ["cells", 1, 2, 3, MOST_ROWS, "summary"]:
        if way not in seen:
            failures.append(f"no stage packed as {way} at any width, so this checks little")
    assert not failures, "\n".join(failures[:40])


# Between each stage and the next, in the header and in every run's row: how far the next one's
# drawing starts past where this one's ends. A cell draws in its content box, past its padding.
STAGE_GAPS = """() => {
    const scope = '.page:not([hidden]) main:not([hidden]) .grid';
    const gaps = (spans) => spans.slice(1).map((span, i) => span[0] - spans[i][1]);
    const heads = [...document.querySelectorAll(`${scope} .stage`)].map(e => {
        const r = e.getBoundingClientRect();
        return [r.left, r.right];
    });
    const rows = [...document.querySelectorAll(`${scope} > [role=row]`)].filter(row => row.querySelector('.run a'))
        .map(row => gaps([...row.querySelectorAll('[aria-colspan]')].map(stage => {
            const shown = [...stage.children].filter(e => e.checkVisibility());
            const first = shown[0].getBoundingClientRect(), last = shown.at(-1).getBoundingClientRect();
            return [first.left + parseFloat(getComputedStyle(shown[0]).paddingLeft), last.right];
        })));
    return {head: gaps(heads), rows};
}"""
# The gap between a grid's stages, however wide they are.
STAGE_GAP = 4


def stages_sit_4px_apart(browser, base):
    """Stages sit 4px apart, in the header and in every run's row, whether they are cells, tiles or
    a summary, one task or thousands, at every width the grid shows its stages at: the 12/20 grid
    had packed stages a tenth of a column apart, a pixel or less."""
    global_pipelines = shell.PIPELINES
    failures, checked = [], 0
    try:
        for name, pipeline, widths in (("packed", packed(), PACKED_WIDTHS),
                                       ("many_stages", body(), [768, 1024, 1440]),
                                       ("big_ish", big_ish(), [800, 1280, 1920])):
            shell.PIPELINES = {name: shell.part("Pipeline", pipeline)}
            page = browser.new_page(viewport={"width": widths[0], "height": 800})
            settle(page, f"{base}/pipeline/{name}", ".grid .run a")
            for width in widths:
                page.set_viewport_size({"width": width, "height": 800})
                page.wait_for_timeout(400)
                found = page.evaluate(STAGE_GAPS)
                for where, gaps in [("header", found["head"])] + [(f"run {r}", g) for r, g in enumerate(found["rows"])]:
                    for s, gap in enumerate(gaps):
                        checked += 1
                        if abs(gap - STAGE_GAP) > 0.5:
                            failures.append(f"{name} at {width}px, {where}: stages {s} and {s + 1} are {gap:.2f}px apart")
            page.close()
    finally:
        shell.PIPELINES = global_pipelines
    print(f"  {checked} gaps between stages checked")
    if checked < 1000:
        failures.append(f"only {checked} gaps checked")
    assert not failures, "\n".join(failures[:40])


# The page in a screenshot `png` (base64): the color at each of `points`, and how many whole pixels
# of each of `boxes` are the page's own ground, `ground`.
PIXELS = """async ([png, points, boxes, ground]) => {
    const bytes = Uint8Array.from(atob(png), c => c.charCodeAt(0));
    const bitmap = await createImageBitmap(new Blob([bytes], {type: 'image/png'}));
    const canvas = new OffscreenCanvas(bitmap.width, bitmap.height);
    const context = canvas.getContext('2d');
    context.drawImage(bitmap, 0, 0);
    const data = context.getImageData(0, 0, bitmap.width, bitmap.height).data;
    const at = (x, y) => {
        const i = (Math.floor(y) * bitmap.width + Math.floor(x)) * 4;
        return [data[i], data[i + 1], data[i + 2]];
    };
    const holes = boxes.map(([l, t, r, b]) => {
        let n = 0;
        for (let y = Math.ceil(t); y < Math.floor(b); y++) {
            for (let x = Math.ceil(l); x < Math.floor(r); x++) {
                n += at(x, y).every((v, k) => Math.abs(v - ground[k]) <= 2);
            }
        }
        return n;
    });
    return {colors: points.map(([x, y]) => at(x, y)), holes};
}"""
# Dark, as the brand draws it: the page's ground, and each state's fill.
GROUND = [0, 0, 0]
COLORS = {"pass": [46, 164, 79], "fail": [229, 72, 77], "running": [31, 79, 224],
          "pending": [124, 196, 255], "skipped": [92, 92, 92], None: [17, 17, 17]}


def pixels(page, points, boxes):
    import base64

    png = base64.b64encode(page.screenshot(animations="disabled")).decode()
    return page.evaluate(PIXELS, [png, points, boxes, GROUND])


def tile_middles(drawn, n, rows):
    """Where the middle of each task's tile is on screen, task by task, down each column."""
    l, t, r, b = drawn
    columns = -(-n // rows)
    whole = n - n % rows
    middles = []
    for task in range(n):
        column = task // rows
        if task < whole:
            share, at = rows, task % rows
        else:
            share, at = n - whole, task - whole
        middles.append([l + (column + 0.5) * (r - l) / columns, t + (at + 0.5) * (b - t) / share])
    return middles


# Each state's fill, by color scheme, the page's ground and a missing task's (the surface): passed
# green and failed red as they always were, queued (pending) light blue, running a deep blue,
# disabled (skipped) black, which on the dark ground, where black would vanish, is a dark gray.
FILLS = {
    "dark": {"pass": (46, 164, 79), "fail": (229, 72, 77), "pending": (124, 196, 255),
             "running": (31, 79, 224), "skipped": (92, 92, 92)},
    "light": {"pass": (46, 164, 79), "fail": (207, 34, 46), "pending": (124, 196, 255),
              "running": (31, 79, 224), "skipped": (0, 0, 0)},
}
GROUNDS = {"dark": (0, 0, 0), "light": (255, 255, 255)}
SURFACES = {"dark": (17, 17, 17), "light": (243, 243, 243)}
FILL_HUES = {"pass": "green", "fail": "red", "pending": "sky blue", "running": "royal blue", "skipped": "black"}
# On the dark ground disabled is gray, not black.
SCHEME_HUES = {"dark": {**FILL_HUES, "skipped": "gray"}, "light": FILL_HUES}
# Where to look at the first cell of each state in the grid: the middle of what it draws (its
# content box, past the gap before it), and its top edge's middle.
CELL_POINTS = """([cells, states]) => Object.fromEntries(states.map(state => {
    const cell = document.querySelector(`${cells}.${state}`);
    const box = cell.getBoundingClientRect();
    const left = box.left + parseFloat(getComputedStyle(cell).paddingLeft);
    const x = (left + box.right) / 2;
    return [state, {middle: [x, (box.top + box.bottom) / 2], edge: [x, box.top + 0.5],
                    animation: getComputedStyle(cell).animationName}];
}))"""
# What a packed stage's tiles and summaries of each state are drawn in.
PACKED_LOOKS = """(states) => Object.fromEntries(states.map(state => {
    const rect = document.querySelector(`.page:not([hidden]) .bar rect.${state}`);
    const share = document.querySelector(`.page:not([hidden]) .summary i.${state}`);
    const of = (e, keys) => e && Object.fromEntries(keys.map(k => [k, getComputedStyle(e)[k]]));
    return [state, {rect: of(rect, ['fill', 'stroke', 'animationName']),
                    share: of(share, ['backgroundColor', 'boxShadow', 'animationName'])}];
}))"""


def to_unit(rgb):
    return tuple(c / 255 for c in rgb)


def css_rgb(rgb):
    return "rgb({}, {}, {})".format(*rgb)


def near(a, b):
    return all(abs(x - y) <= 3 for x, y in zip(a, b))


def packed_stages_have_no_gaps(browser, base):
    """On screen, in the dark: no pixel inside any packed stage's rectangle is the page's black, in
    any row, at 1920, 1280 or 800px, tiles or summary; and each task's tile is its state's color
    where the column-major order puts it (the first task top left, the second under it), in 1 to
    12 rows."""
    global_pipelines = shell.PIPELINES
    shell.PIPELINES = {"packed": shell.part("Pipeline", packed())}
    page = browser.new_page(viewport={"width": 1920, "height": 800}, color_scheme="dark")
    failures, checked = [], 0
    try:
        settle(page, f"{base}/pipeline/packed", ".grid .run a")
        for width in (1920, 1280, 800):
            page.set_viewport_size({"width": width, "height": 800})
            page.wait_for_timeout(400)
            page.mouse.move(0, 0)
            boxes, points, expected = [], [], []
            for number, mixed in ((2, True), (1, False)):
                stages = page.evaluate(STAGES_OF, packed_run_id(number))
                for (name, n), stage in zip(PACKED_STAGES, stages):
                    if stage["drawn"] is None:
                        continue
                    l, t, r, b = stage["drawn"]
                    boxes.append([l + 1, t + 1, r - 1, b - 1])
                    rows = packing(stage["head"][2] - stage["head"][0], n)
                    if rows in ("cells", "summary"):
                        continue
                    states = packed_states(name, n) if mixed else ["pass"] * n
                    for task, middle in enumerate(tile_middles(stage["drawn"], n, rows)):
                        points.append(middle)
                        expected.append((f"{width}px run {number} {name}_{task} in {rows} rows", states[task]))
            found = pixels(page, points, boxes)
            for box, holes in zip(boxes, found["holes"]):
                if holes:
                    failures.append(f"{width}px: {holes} black pixels inside the stage at {box}")
            for (what, state), color in zip(expected, found["colors"]):
                checked += 1
                if not near(color, COLORS[state]):
                    failures.append(f"{what}: {color}, not {state}'s {COLORS[state]}")
    finally:
        page.close()
        shell.PIPELINES = global_pipelines
    print(f"  {checked} tiles' colors checked")
    if checked < 100:
        failures.append(f"only {checked} tiles checked")
    assert not failures, "\n".join(failures[:40])


def states_draw_in_their_colors(browser, base):
    """In dark and in light, each state is drawn in its color, on the grid's cells, a packed stage's
    tiles and summary shares alike, every one a solid fill with no edge, outline, stroke or shadow:
    passed green and failed red as ever, queued (pending) light blue, running a deeper blue that
    pulses, disabled (skipped) black. Queued and disabled are nothing alike, and running is the
    deeper blue. On the dark ground a disabled task is a dark gray that stands 3:1 from the page and
    2.5:1 from a missing task's near-black, so it reads as neither a gap nor a missing task; on the
    light ground it is black. On a phone, a run's one cell is its worst task's color."""
    states = list(FILL_HUES)
    failures = []
    global_pipelines = shell.PIPELINES
    try:
        for scheme in ("dark", "light"):
            fills, ground, surface = FILLS[scheme], GROUNDS[scheme], SURFACES[scheme]
            for state, fill in fills.items():
                if hue_of(to_unit(fill)) != SCHEME_HUES[scheme][state]:
                    failures.append(f"{scheme}: {state}'s {fill} reads as {hue_of(to_unit(fill))}")
            if luminance(to_unit(fills["running"])) >= luminance(to_unit(fills["pending"])) / 2:
                failures.append(f"{scheme}: running's blue is not far deeper than queued's")
            if contrast(to_unit(fills["pending"]), to_unit(fills["skipped"])) < 3:
                failures.append(f"{scheme}: queued and disabled stand too close")
            if contrast(to_unit(fills["skipped"]), to_unit(ground)) < 3:
                failures.append(f"{scheme}: a disabled task {fills['skipped']} hardly stands from the ground")
            if contrast(to_unit(fills["skipped"]), to_unit(surface)) < 2.5:
                failures.append(f"{scheme}: a disabled task {fills['skipped']} looks like a missing one {surface}")

            # many_stages shows passed, queued and skipped tasks a cell each at 1440px; big_ish, at
            # 1920px, failed and running ones.
            for name, width, shown in (("big_ish", 1920, ["fail", "running"]),
                                       ("many_stages", 1440, ["pass", "pending", "skipped"])):
                page = browser.new_page(viewport={"width": width, "height": 800}, color_scheme=scheme)
                settle(page, f"{base}/pipeline/{name}", ".grid .cell")
                page.mouse.move(0, 0)
                cells = page.evaluate(CELL_POINTS, [CELLS, shown])
                points = [cells[state]["middle"] for state in shown] + [cells[state]["edge"] for state in shown]
                found = pixels(page, points, [])["colors"]
                for state, color, rim in zip(shown, found, found[len(shown):]):
                    if not near(color, fills[state]) or not near(rim, fills[state]):
                        failures.append(f"{scheme}: a {state} cell is {color} edged {rim}, not {fills[state]} through")
                    want = "pulse" if state == "running" else "none"
                    if cells[state]["animation"] != want:
                        failures.append(f"{scheme}: a {state} cell's animation is {cells[state]['animation']}")
                    print(f"  {scheme}: a {state} cell is {color}, edged {rim}")
                if name == "big_ish":
                    page.close()

            # A phone shows each run as one cell, its worst task's.
            page.set_viewport_size({"width": 320, "height": 800})
            page.wait_for_timeout(300)
            whole = page.evaluate("""() => [...document.querySelectorAll('.page:not([hidden]) .grid .whole .cell')]
                .map(cell => [cell.classList[1], getComputedStyle(cell).backgroundColor])""")
            if sorted(state for state, _ in whole) != ["fail", "pass", "running"]:
                failures.append(f"{scheme}: a phone's runs are {whole}")
            for state, color in whole:
                if color != css_rgb(fills[state]):
                    failures.append(f"{scheme}: a phone's {state} run is {color}")
            page.close()

            # At 800px the packed stages are tiles, and Huge a summary.
            page = packed_page(browser, base, 800, 800, scheme=scheme)
            looks = page.evaluate(PACKED_LOOKS, states)
            for state in states:
                rect, share = looks[state]["rect"], looks[state]["share"]
                if rect is None or share is None:
                    failures.append(f"{scheme}: no {state} tile or summary share to look at: {looks[state]}")
                    continue
                if rect["fill"] != css_rgb(fills[state]) or share["backgroundColor"] != css_rgb(fills[state]):
                    failures.append(f"{scheme}: a {state} tile is {rect['fill']}, its share {share['backgroundColor']}")
                if rect["stroke"] != "none" or share["boxShadow"] != "none":
                    failures.append(f"{scheme}: a {state} tile's edge is {rect['stroke']}, its share's {share['boxShadow']}")
                want = "pulse" if state == "running" else "none"
                if rect["animationName"] != want or share["animationName"] != want:
                    failures.append(f"{scheme}: a {state} tile and share animate {rect['animationName']}, {share['animationName']}")
            page.close()
            # packed_page serves the packed pipeline alone.
            shell.PIPELINES = global_pipelines
    finally:
        shell.PIPELINES = global_pipelines
    assert not failures, "\n".join(failures)


# The bar's drawing as it looks now: its outline, shadow, filter and opacity, what lies over it, and
# the bar's own background and outline.
BAR_LOOK = """(bar) => {
    const drawn = getComputedStyle(bar.firstElementChild);
    const own = getComputedStyle(bar);
    const over = getComputedStyle(bar, '::after');
    return {outline: [own.outlineStyle, drawn.outlineStyle], shadow: [own.boxShadow, drawn.boxShadow],
            filter: drawn.filter, opacity: drawn.opacity, over: over.content === 'none' ? null : over.backgroundColor,
            background: own.backgroundColor, animation: drawn.animationName,
            released: bar.classList.contains('released')};
}"""
# The points, a whole pixel apart and every one wholly inside `bar`'s rectangle, that do not take the
# pointer as the bar. (A pixel its edge cuts is its neighbour's as often as its own.)
BAR_HIT = """(bar) => {
    const box = bar.getBoundingClientRect();
    const misses = [];
    for (let x = Math.ceil(box.left); x + 1 <= box.right; x++) {
        for (let y = Math.ceil(box.top); y + 1 <= box.bottom; y += 4) {
            if (document.elementFromPoint(x, y)?.closest('a') !== bar) misses.push([x, y]);
        }
    }
    return misses;
}"""
# A cell's light: a fifth of white over it, as a hovered cell mixes in.
LIT = "rgba(255, 255, 255, 0.22)"


def packed_stages_light_up_whole(browser, base):
    """A packed stage is one target: every pixel of its rectangle takes the pointer as its link, and
    hovered anywhere in it the whole stage lights up gently, as a cell does (a fifth of white over
    its colors), with no outline or white edge, and no other stage lights; pressed, it turns white,
    and fades back once released, like a button."""
    global_pipelines = shell.PIPELINES
    shell.PIPELINES = {"packed": shell.part("Pipeline", packed())}
    page = browser.new_page(viewport={"width": 1280, "height": 800}, color_scheme="dark")
    failures = []
    try:
        settle(page, f"{base}/pipeline/packed", ".grid a.bar")
        bars = page.locator(".page:not([hidden]) main:not([hidden]) .grid a.bar")
        count = bars.count()
        if count < 6:
            failures.append(f"only {count} packed stages at 1280px")
        page.mouse.move(0, 0)
        rest = [bars.nth(i).evaluate(BAR_LOOK) for i in range(count)]
        for i in range(count):
            misses = bars.nth(i).evaluate(BAR_HIT)
            if misses:
                failures.append(f"bar {i}: {len(misses)} points in it miss it, first {misses[0]}")
        for i, look in enumerate(rest):
            if look["over"] is not None or look["outline"] != ["none", "none"]:
                failures.append(f"bar {i} at rest looks {look}")
        for i in range(count):
            page.mouse.move(0, 0)
            bar = bars.nth(i)
            box = bar.bounding_box()
            for across in (0.02, 0.5, 0.98):
                # A pixel and a half in from either end: the next stage's drawing takes the pointer
                # a fraction of a pixel before its box starts.
                x = min(max(box["width"] * across, 1.5), box["width"] - 1.5)
                page.mouse.move(box["x"] + x, box["y"] + box["height"] * 0.8)
                looks = [bars.nth(j).evaluate(BAR_LOOK) for j in range(count)]
                lit = [j for j, (now, was) in enumerate(zip(looks, rest)) if now != was]
                look = looks[i]
                white_edge = any("255, 255, 255" in shadow for shadow in look["shadow"])
                if (lit != [i] or look["over"] != LIT or look["outline"] != ["none", "none"] or white_edge
                        or "brightness" in look["filter"]):
                    failures.append(f"pointing {across:.0%} across bar {i} lights {lit}: {look}")
        page.mouse.move(0, 0)
        page.wait_for_timeout(SETTLE_MS)
        bar = bars.nth(2)
        box = bar.bounding_box()
        page.mouse.move(box["x"] + box["width"] / 2, box["y"] + box["height"] / 2)
        page.mouse.down()
        pressed = bar.evaluate(BAR_LOOK)
        if pressed["background"] != WHITE or pressed["opacity"] != "0" or pressed["over"] is not None:
            failures.append(f"a pressed bar looks {pressed}")
        page.mouse.move(0, 0)
        page.mouse.up()
        released = bar.evaluate(BAR_LOOK)
        if not released["released"] or released["animation"] != "appear":
            failures.append(f"a released bar looks {released}")
    finally:
        page.close()
        shell.PIPELINES = global_pipelines
    assert not failures, "\n".join(failures)


# The popup as it is: shown or not, which side of its stage, its box, whether it takes the pointer,
# the task marked in it (the one the pointer is over along the stage), how far its track of tasks
# is slid, and each task in it: its element, link, box, name, the name's box and tilt, and whether
# anything would cut the name short.
POPUP = """() => {
    const popup = document.querySelector('.page:not([hidden]) .popup');
    const box = e => { const r = e.getBoundingClientRect(); return [r.left, r.top, r.right, r.bottom]; };
    const at = popup.querySelector('.chip.at');
    const track = popup.querySelector('.track');
    const strip = popup.querySelector('.strip');
    const chips = [...popup.querySelectorAll('.track > .chip')].map(chip => {
        const name = chip.querySelector('span');
        const look = getComputedStyle(chip), named = getComputedStyle(name);
        const turn = new DOMMatrix(named.transform);
        return {tag: chip.tagName.toLowerCase(), href: chip.getAttribute('href'), box: box(chip),
                name: name.textContent, title: chip.title, state: chip.className, nameBox: box(name),
                angle: Math.atan2(turn.b, turn.a) * 180 / Math.PI, ground: look.backgroundColor,
                cut: [look.textOverflow, named.textOverflow, named.overflow, look.overflow]};
    });
    return {shown: !popup.hidden && popup.checkVisibility(),
            side: ['above', 'below'].find(side => popup.classList.contains(side)) ?? null,
            box: box(popup), events: getComputedStyle(popup).pointerEvents,
            counts: popup.querySelector('.counts')?.textContent,
            at: at?.querySelector('span').textContent, state: at?.className, atBox: at ? box(at) : null,
            shift: track ? new DOMMatrix(getComputedStyle(track).transform).e : null,
            strip: strip ? box(strip) : null, chips, wide: innerWidth, high: innerHeight};
}"""
# The track's slide on each of the next `frames` frames.
SLIDES = """(frames) => new Promise(done => {
    const shifts = [];
    const track = () => document.querySelector('.page:not([hidden]) .popup .track');
    const look = () => {
        shifts.push(new DOMMatrix(getComputedStyle(track()).transform).e);
        if (shifts.length < frames) requestAnimationFrame(look); else done(shifts);
    };
    requestAnimationFrame(look);
})"""


def packed_page(browser, base, width, height, suffix="", scheme="dark", every=1, **options):
    """A page of the packed pipeline (every `every`th name ending in `suffix`), settled."""
    shell.PIPELINES = {"packed": shell.part("Pipeline", packed(suffix, every))}
    page = browser.new_page(viewport={"width": width, "height": height}, color_scheme=scheme, **options)
    # Attached, not visible: a phone packs no stage, one cell standing for its tasks.
    settle(page, f"{base}/pipeline/packed", ".grid a.bar", "attached")
    return page


def stage_box(page, name, run=2):
    """Where packed stage `name` of run `run` draws its tasks: left, top, right, bottom."""
    stages = page.evaluate(STAGES_OF, packed_run_id(run))
    s = [stage for stage, _ in PACKED_STAGES].index(name)
    return stages[s]["drawn"]


def point_at(page, name, across, run=2, wait=600):
    """Right-clicks `across` (0 to 1) stage `name`, at its middle, which opens its popup there, and
    returns the popup once its tasks have glided there."""
    l, t, r, b = stage_box(page, name, run)
    page.mouse.click(l + (r - l) * across, (t + b) / 2, button="right")
    page.wait_for_timeout(wait)
    return page.evaluate(POPUP)


def move_to(page, x, y, wait=600):
    """Moves the pointer to `x`, `y` and returns the popup once its tasks have glided there."""
    page.mouse.move(x, y)
    page.wait_for_timeout(wait)
    return page.evaluate(POPUP)


def close(page):
    """Closes the popup with Escape, takes the pointer off every stage and the popup, and waits."""
    page.keyboard.press("Escape")
    page.mouse.move(5, 5)
    page.wait_for_timeout(SETTLE_MS)


def the_popup_scrubs_through_a_stage(browser, base):
    """Right-clicked, a packed stage's popup shows its tasks side by side, taking the pointer and
    spanning the window. Moved across the stage a pixel at a time (motion reduced, so each move shows at once),
    the task it marks never goes back, and lies under the pointer wherever the tasks are not at
    their ends. Over a column of tiles, its left side marks the column's top task and its right side
    the bottom one. Over a summary, it goes through the tasks by state, so over the red it marks a
    failed one. Escape closes it."""
    global_pipelines = shell.PIPELINES
    page = packed_page(browser, base, 1280, 800, reduced_motion="reduce")
    failures = []
    try:
        stages = page.evaluate(STAGES_OF, packed_run_id(2))
        for (name, n), stage in zip(PACKED_STAGES, stages):
            rows = packing(stage["head"][2] - stage["head"][0], n)
            if rows in ("cells", "summary") or name not in ("Six", "Forty", "Many"):
                continue
            names = [f"{name.lower()}_{t}" for t in range(n)]
            l, t, r, b = stage["drawn"]
            y = (t + b) / 2
            columns = -(-n // rows)
            width = (r - l) / columns
            before, steps, under = None, 0, 0
            x = l + 0.5
            page.mouse.click(x, y, button="right")
            while x < r - 0.5:
                page.mouse.move(x, y)
                popup = page.evaluate(POPUP)
                if not popup["shown"] or popup["events"] == "none":
                    failures.append(f"{name} at {x:.1f}: the popup is {popup['shown']}, {popup['events']}")
                    break
                left, top, right, bottom = popup["box"]
                if left > 0.5 or right < 1280 - 0.5 or top < 0 or bottom > 800:
                    failures.append(f"{name} at {x:.1f}: the popup is at {popup['box']}")
                now = names.index(popup["at"])
                if before is not None and now < before:
                    failures.append(f"{name}: from {x - 1:.1f} to {x:.1f}px it goes back from {before} to {now}")
                ends = popup["chips"][-1]["box"][2] if popup["chips"] else 0
                slid_inside = popup["shift"] < -0.5 and ends > 1280 + 0.5
                if slid_inside:
                    under += 1
                    al, _, ar, _ = popup["atBox"]
                    if not al - 0.5 <= x <= ar + 0.5:
                        failures.append(f"{name} at {x:.1f}: {popup['at']} is at {al:.1f}..{ar:.1f}, not under it")
                before, steps, x = now, steps + 1, x + 1
            # Each whole column's left side is its top task, its right side its bottom one.
            for column in range(min(columns - 1, 6)):
                for across, task in ((0.1, column * rows), (0.9, column * rows + rows - 1)):
                    page.mouse.move(l + (column + across) * width, y)
                    shown = page.evaluate(POPUP)["at"]
                    if shown != names[task]:
                        failures.append(f"{name}: {across:.0%} across column {column} shows {shown}, not {names[task]}")
            print(f"  {name}: {n} tasks in {rows} rows, {steps} pointer moves across {r - l:.0f}px, {under} with the task under it")
        # The summary, which Huge is at 800px: over its red, a failed task. The popup over Many
        # goes first: at 800px it may lie over Huge's row, and take the click.
        close(page)
        page.set_viewport_size({"width": 800, "height": 800})
        page.wait_for_timeout(400)
        huge = page.evaluate(STAGES_OF, packed_run_id(2))[-1]
        if huge["summary"] is None:
            failures.append(f"Huge is not a summary at 800px: {huge['viewBox']}")
        else:
            (_, (fl, ft, fr, fb)), = [s for s in huge["summary"] if s[0] == "fail"]
            page.mouse.click((fl + fr) / 2, (ft + fb) / 2, button="right")
            popup = page.evaluate(POPUP)
            if "fail" not in (popup["state"] or "") or "failed" not in (popup["counts"] or ""):
                failures.append(f"over Huge's red the popup shows {popup['at']}, {popup['state']}, {popup['counts']}")
            # At the window's right edge it is still the window's width, no more.
            page.mouse.move(huge["drawn"][2] - 1, (ft + fb) / 2)
            popup = page.evaluate(POPUP)
            if abs(popup["box"][0]) > 0.5 or abs(popup["box"][2] - 800) > 0.5:
                failures.append(f"at the right edge the popup spans {popup['box']}")
        close(page)
        if page.evaluate(POPUP)["shown"]:
            failures.append("after Escape the popup stays")
    finally:
        page.close()
        shell.PIPELINES = global_pipelines
    assert not failures, "\n".join(failures[:40])


def the_popup_spans_the_window_flush_against_the_stage(browser, base):
    """The popup is the window's whole width, edge to edge, and lies against its stage with no gap:
    under it where the window has more room below (a stage near the top), over it where it has more
    above (near the bottom), never past the window either way."""
    global_pipelines = shell.PIPELINES
    page = packed_page(browser, base, 1280, 800)
    failures = []
    try:
        for name in ("Forty", "Thousand"):
            for run in (2, 1):
                l, t, r, b = stage_box(page, name, run)
                popup = point_at(page, name, 0.5, run)
                left, top, right, bottom = popup["box"]
                where = f"{name} of run {run} at 800px tall"
                if right - left < popup["wide"] - 2 or left > 0.5:
                    failures.append(f"{where}: the popup spans {left:.1f}..{right:.1f} of {popup['wide']}")
                if popup["side"] != "below" or abs(top - b) > 0.5 or bottom > 800.5:
                    failures.append(f"{where}: the popup is {popup['side']} at {popup['box']}, the stage ends at {b:.1f}")
                close(page)
        # So short a window that the rows are near its bottom.
        l, t, r, b = stage_box(page, "Thousand", 1)
        high = int(b + 40)
        page.set_viewport_size({"width": 1280, "height": high})
        page.wait_for_timeout(400)
        for name in ("Forty", "Thousand"):
            for run in (2, 1):
                l, t, r, b = stage_box(page, name, run)
                popup = point_at(page, name, 0.5, run)
                left, top, right, bottom = popup["box"]
                where = f"{name} of run {run} at {high}px tall"
                if t < high - b:
                    failures.append(f"{where}: the stage at {t:.1f}..{b:.1f} has more room below")
                if right - left < popup["wide"] - 2 or left > 0.5:
                    failures.append(f"{where}: the popup spans {left:.1f}..{right:.1f} of {popup['wide']}")
                if popup["side"] != "above" or abs(bottom - t) > 0.5 or top < -0.5:
                    failures.append(f"{where}: the popup is {popup['side']} at {popup['box']}, the stage starts at {t:.1f}")
                close(page)
    finally:
        page.close()
        shell.PIPELINES = global_pipelines
    assert not failures, "\n".join(failures)


# Long enough to be a real test's name: 60 characters.
LONG = "_checks_the_scheduler_hands_a_slot_to_the_oldest_run"


def names_rise_as_tasks_close_in(browser, base):
    """Each task's name in the popup shows whole, with no ellipsis or anything cutting it short,
    inside the popup, starting inside its own task's place, and no task's ground hides another's
    name. They tilt as little as keeps the longest inside its place: steeply where it nearly fits
    (Forty's 40 across 1920px, 48px each: short names at about 74 degrees, long ones 88), upright
    once it does not (40 across 1280px, 32px each; Many's 150, Thousand's 1000), and at the same
    angle for every task of a stage. At a stage's right end the last name shows whole, inside the
    window. (popup_names_stay_in_their_own_task holds each inside its place.)"""
    global_pipelines = shell.PIPELINES
    failures, angles = [], {}
    try:
        # Long names make the header tall, so the rows are low and the popup goes above them; short
        # ones leave them high, and it goes below.
        for suffix, wide, name, want in ((LONG, 1920, "Forty", "steep"), (LONG, 1280, "Forty", "90"),
                                         (LONG, 1280, "Many", "90"), (LONG, 1280, "Thousand", "90"),
                                         ("", 1920, "Forty", "steep"), ("", 1280, "Thousand", "90")):
            page = packed_page(browser, base, wide, 800, suffix, reduced_motion="reduce")
            try:
                for across in (0.5, 0.99):
                    popup = point_at(page, name, across)
                    where = f"{name} at {wide}px, {across:.0%} across"
                    chips = popup["chips"]
                    if not chips:
                        failures.append(f"{where}: no tasks in the popup")
                        continue
                    tilts = {round(chip["angle"], 1) for chip in chips}
                    # Under the stage a name reads down from it, clockwise; over it, up toward it.
                    angle = chips[0]["angle"] * {"below": 1, "above": -1}.get(popup["side"], 0)
                    angles[f"{name}{suffix and ' (long)'} at {wide}px, {popup['side']}"] = angle
                    if len(tilts) != 1:
                        failures.append(f"{where}: names at {tilts}")
                    ok = {"90": abs(angle - 90) < 0.5, "steep": 60 < angle < 89.5}[want]
                    if not ok:
                        failures.append(f"{where}: names at {angle:.1f} degrees, not {want}")
                    left, top, right, bottom = popup["box"]
                    for chip in chips:
                        if not chip["name"].endswith(suffix) or chip["name"] not in chip["title"]:
                            failures.append(f"{where}: a task's name is {chip['name']!r}")
                        if "ellipsis" in chip["cut"] or chip["cut"][2] != "visible":
                            failures.append(f"{where}: {chip['name']} could be cut short: {chip['cut']}")
                        # Only the task the pointer is over lights up: no other ground covers the popup's,
                        # but a running task's, filled with running's blue.
                        if "running" in chip["state"].split():
                            if chip["ground"] != "rgb(31, 79, 224)":
                                failures.append(f"{where}: {chip['name']} is running, its ground {chip['ground']}, not running's blue")
                        elif " at" not in chip["state"] and chip["ground"] != "rgba(0, 0, 0, 0)":
                            failures.append(f"{where}: {chip['name']} has a ground of its own: {chip['ground']}")
                        nl, nt, nr, nb = chip["nameBox"]
                        cl, _, cr, _ = chip["box"]
                        if nt < top - 0.5 or nb > bottom + 0.5:
                            failures.append(f"{where}: {chip['name']} at {nt:.1f}..{nb:.1f}, the popup {top:.1f}..{bottom:.1f}")
                        if cl >= 0 and cr <= popup["wide"] and nl < cl - 0.5:
                            failures.append(f"{where}: {chip['name']} starts at {nl:.1f}, its task at {cl:.1f}")
                        fits = wide == 1920 or across > 0.99 and chip is chips[-1]
                        if fits and (nl < -0.5 or nr > popup["wide"] + 0.5):
                            failures.append(f"{where}: {chip['name']} at {nl:.1f}..{nr:.1f}, past the window")
                    if bottom > 800.5 or top < -0.5:
                        failures.append(f"{where}: the popup is at {popup['box']}")
                    close(page)
            finally:
                page.close()
    finally:
        shell.PIPELINES = global_pipelines
    print("  " + ", ".join(f"{k}: {v:.1f} degrees" for k, v in angles.items()))
    assert not failures, "\n".join(failures[:40])


# Each task in the popup: its box, the box of its name's text as drawn (a Range over it, so the
# glyphs' line and not the span's layout box, transforms included), its name's transform (its
# tilt), and the popup's own box.
POPUP_NAMES = """() => {
    const popup = document.querySelector('.page:not([hidden]) .popup');
    const box = r => [r.left, r.top, r.right, r.bottom];
    return {shown: !popup.hidden && popup.checkVisibility(), box: box(popup.getBoundingClientRect()),
            side: ['above', 'below'].find(side => popup.classList.contains(side)) ?? null,
            chips: [...popup.querySelectorAll('.track > .chip')].map(chip => {
                const range = document.createRange();
                range.selectNodeContents(chip.querySelector('span'));
                return {name: range.toString(), box: box(chip.getBoundingClientRect()),
                        text: box(range.getBoundingClientRect()),
                        tilt: getComputedStyle(chip.querySelector('span')).transform};
            })};
}"""
# The widths, each with its window's height, a phone's to a big monitor's.
POPUP_WIDTHS = [(320, 640), (390, 844), (640, 800), (768, 1024), (1024, 768), (1280, 800), (1440, 900),
                (1920, 1080)]
# Short names, long ones (60 characters), and long ones among short ones (every third), which the
# longest decides.
POPUP_NAMES_OF = [("short", "", 1), ("long", LONG, 1), ("mixed", LONG, 3)]


def popup_names_stay_in_their_own_task(browser, base):
    """Each task in the popup is its own click box, and its name is drawn inside it, within a pixel,
    never across a neighbour's box nor past the popup (the 12/20 report: names tilted 45 degrees ran
    out of their 49px boxes across the next ones'). At every width from a phone's to 1920px, dark
    and light, for every packed stage (40 to 6,000 tasks) at its start, middle and end, with short
    names, long ones and a mix. The boxes are 24px square or more and never overlap. A phone (640px
    or less) packs no stage, one cell standing for its tasks, so no popup opens there."""
    global_pipelines = shell.PIPELINES
    failures, counted, worst = [], 0, {}
    try:
        for wide, high in POPUP_WIDTHS:
            for scheme in ("dark", "light"):
                for kind, suffix, every in POPUP_NAMES_OF:
                    page = packed_page(browser, base, wide, high, suffix, scheme, every, reduced_motion="reduce")
                    try:
                        bars = page.evaluate(STAGES_OF, packed_run_id(2))
                        packed_here = [name for (name, _), stage in zip(PACKED_STAGES, bars)
                                       if any(link["bar"] for link in stage["links"])]
                        if wide <= 640:
                            if packed_here:
                                failures.append(f"{wide}px: a phone packs {packed_here}")
                            continue
                        if not {"Thousand", "Huge"} <= set(packed_here):
                            failures.append(f"{wide}px: only {packed_here} pack")
                        # A right click on another stage moves the popup there: no closing between.
                        for name in packed_here:
                            for across in (0.01, 0.5, 0.99):
                                where = f"{wide}px {scheme} {kind} {name} {across:.0%} across"
                                # A right click lands on whole pixels: the stage's own, however narrow.
                                l, t, r, b = stage_box(page, name)
                                x = min(max(round(l + (r - l) * across), math.ceil(l)), math.floor(r) - 1)
                                page.mouse.click(x, (t + b) / 2, button="right")
                                page.wait_for_timeout(100)
                                popup = page.evaluate(POPUP_NAMES)
                                wrong, out = names_outside(where, popup)
                                failures.extend(wrong)
                                if not all(chip["name"].startswith(f"{name.lower()}_") for chip in popup["chips"]):
                                    failures.append(f"{where}: the popup shows {popup['chips'][:1]}")
                                counted += len(popup["chips"])
                                worst[wide] = max(worst.get(wide, 0.0), out)
                    finally:
                        page.close()
    finally:
        shell.PIPELINES = global_pipelines
    print(f"  {counted} names checked; the furthest one is drawn outside its box, by width: "
          + ", ".join(f"{wide}px {out:.1f}px" for wide, out in worst.items()))
    assert not failures, "\n".join(failures[:40]) + f"\n… {len(failures)} in all"


def names_outside(where, popup):
    """What is wrong with `popup`'s tasks (a name past its own box or the popup's, names at more than
    one angle, a box under 24px, boxes that overlap, or no tasks at all), and how far past its box
    the furthest name is drawn."""
    if not popup["shown"] or not popup["chips"]:
        return [f"{where}: no popup ({popup['shown']}) or no tasks in it"], 0.0
    failures, furthest = [], 0.0
    # One angle for every name, short or long (the 12/20 report of short names lying flat among
    # upright long ones).
    tilts = {chip["tilt"] for chip in popup["chips"]}
    if len(tilts) > 1:
        failures.append(f"{where}: its names are drawn at {len(tilts)} angles: {sorted(tilts)}")
    pl, pt, pr, pb = popup["box"]
    chips = sorted(popup["chips"], key=lambda chip: chip["box"][0])
    for chip in chips:
        cl, ct, cr, cb = chip["box"]
        tl, tt, tr, tb = chip["text"]
        if cr - cl < TARGET - 0.01 or cb - ct < TARGET - 0.01:
            failures.append(f"{where}: {chip['name']}'s box is {cr - cl:.1f} by {cb - ct:.1f}")
        out = max(cl - tl, tr - cr, ct - tt, tb - cb)
        furthest = max(furthest, out)
        if out > 1:
            failures.append(f"{where}: {chip['name']!r} is drawn {out:.1f}px outside its box: "
                            f"text {tl:.1f}..{tr:.1f} x {tt:.1f}..{tb:.1f}, box {cl:.1f}..{cr:.1f} x {ct:.1f}..{cb:.1f}")
        # Slid partly past the window's edge, a task is cut by it; inside it, its name is in the popup.
        if cl >= pl and cr <= pr and max(pl - tl, tr - pr, pt - tt, tb - pb) > 1:
            failures.append(f"{where}: {chip['name']!r} at {chip['text']}, past the popup at {popup['box']}")
    for a, b in zip(chips, chips[1:]):
        if a["box"][2] > b["box"][0] + 0.05:
            failures.append(f"{where}: {a['name']} ends at {a['box'][2]:.2f}, past {b['name']}'s start {b['box'][0]:.2f}")
    return failures, furthest


def the_popup_glides_then_holds_for_the_pointer(browser, base):
    """Moved along a stage, the popup's tasks glide to where the pointer is over several frames,
    each a little nearer, never past it, and arrive; where motion is reduced they are there at once.
    Once the pointer goes into the popup they stop where they are, mid-glide too, and stay put."""
    global_pipelines = shell.PIPELINES
    failures = []
    try:
        page = packed_page(browser, base, 1280, 800)
        try:
            # A right click's position is whole pixels, a move's has fractions: so once open, moves.
            point_at(page, "Thousand", 0.1)
            l, t, r, b = stage_box(page, "Thousand")
            end = move_to(page, l + (r - l) * 0.12, (t + b) / 2)["shift"]
            start = move_to(page, l + (r - l) * 0.1, (t + b) / 2)["shift"]
            page.mouse.move(l + (r - l) * 0.12, (t + b) / 2)
            shifts = page.evaluate(SLIDES, 40)
            between = [s for s in shifts if abs(s - start) > 0.5 and abs(s - end) > 0.5]
            steps = [b - a for a, b in zip(shifts, shifts[1:])]
            print(f"  from {start:.0f} to {end:.0f}px: {', '.join(f'{s:.0f}' for s in shifts[:12])}, …")
            if len(between) < 4:
                failures.append(f"from {start} to {end} it went {shifts}: no glide")
            if any(step * (end - start) < -0.01 for step in steps) or abs(shifts[-1] - end) > 0.5:
                failures.append(f"from {start} to {end} it went {shifts}")
            # Into the popup mid-glide: the tasks stop and stay.
            page.mouse.move(l + (r - l) * 0.1, (t + b) / 2)
            page.wait_for_timeout(30)
            popup = page.evaluate(POPUP)
            page.mouse.move(l + (r - l) * 0.1, popup["strip"][1] + 30)
            held = page.evaluate(POPUP)
            page.wait_for_timeout(500)
            later = page.evaluate(POPUP)
            if not later["shown"] or abs(later["shift"] - held["shift"]) > 0.5:
                failures.append(f"in the popup its tasks went from {held['shift']} to {later['shift']} ({later['shown']})")
            if abs(later["shift"] - start) < 1:
                failures.append(f"in the popup mid-glide it went on to {later['shift']}, as if never entered")
            close(page)
        finally:
            page.close()
        page = packed_page(browser, base, 1280, 800, reduced_motion="reduce")
        try:
            point_at(page, "Thousand", 0.1)
            l, t, r, b = stage_box(page, "Thousand")
            page.mouse.move(l + (r - l) * 0.12, (t + b) / 2)
            shifts = page.evaluate(SLIDES, 3)
            settled = page.evaluate(POPUP)["shift"]
            if any(abs(s - settled) > 0.5 for s in shifts) or abs(settled - end) > 0.5:
                failures.append(f"with motion reduced it went {shifts}, then {settled}, to {end}")
        finally:
            page.close()
    finally:
        shell.PIPELINES = global_pipelines
    assert not failures, "\n".join(failures)


def the_pointer_goes_from_anywhere_on_the_stage_into_the_popup(browser, base):
    """Right-clicked at the left, middle or right of a packed stage, at its top, middle or bottom, the
    pointer goes into the popup, straight down or slanting either way, a step at a time, and the popup
    stays, with a task under the pointer. Off both, it stays too, until Escape."""
    global_pipelines = shell.PIPELINES
    page = packed_page(browser, base, 1280, 800)
    failures, tries = [], 0
    try:
        for name in ("Forty", "Thousand"):
            l, t, r, b = stage_box(page, name)
            for across in (0.02, 0.5, 0.98):
                x = l + (r - l) * across
                for y, slant in ((t + 1, 0), ((t + b) / 2, 0), (b - 1, 0), ((t + b) / 2, -40), ((t + b) / 2, 40)):
                    where = f"{name} from {across:.0%} across, {y - t:.0f}px down, slanting {slant}px"
                    page.mouse.click(x, y, button="right")
                    page.wait_for_timeout(50)
                    popup = page.evaluate(POPUP)
                    if not popup["shown"]:
                        failures.append(f"{where}: no popup")
                        continue
                    into = (x + slant, popup["strip"][1] + 30)
                    page.mouse.move(*into, steps=10)
                    page.wait_for_timeout(SETTLE_MS)
                    popup = page.evaluate(POPUP)
                    under = page.evaluate("([x, y]) => document.elementFromPoint(x, y)?.closest('.popup .chip')?.className ?? null", list(into))
                    tries += 1
                    if not popup["shown"] or under is None:
                        failures.append(f"{where}: in the popup it is {popup['shown']}, under the pointer {under}")
                    page.mouse.move(5, 5, steps=5)
                    page.wait_for_timeout(SETTLE_MS)
                    if not page.evaluate(POPUP)["shown"]:
                        failures.append(f"{where}: off it and the stage, the popup goes")
                    close(page)
                    if page.evaluate(POPUP)["shown"]:
                        failures.append(f"{where}: after Escape, the popup stays")
    finally:
        page.close()
        shell.PIPELINES = global_pipelines
    print(f"  {tries} ways into the popup")
    assert not failures, "\n".join(failures)


def the_popup_is_links_edge_to_edge(browser, base):
    """The popup's tasks are rectangles side by side, each 24px square or more, every one sharing an
    edge with the next, and every point across the popup's strip of them takes the pointer as one:
    no gap. Each with a page is a link to it, as its cell would be (a skipped task or one the run
    predates has none). Hovered, one lights up; clicked, it opens its task's page."""
    global_pipelines = shell.PIPELINES
    page = packed_page(browser, base, 1280, 800)
    failures = []
    try:
        for name in ("Forty", "Many", "Thousand"):
            popup = point_at(page, name, 0.5)
            sl, st, sr, sb = popup["strip"]
            chips = sorted(popup["chips"], key=lambda chip: chip["box"][0])
            seen = [chip for chip in chips if chip["box"][2] > 0 and chip["box"][0] < popup["wide"]]
            if seen[0]["box"][0] > 0.5 or seen[-1]["box"][2] < popup["wide"] - 0.5:
                failures.append(f"{name}: the tasks span {seen[0]['box'][0]:.1f}..{seen[-1]['box'][2]:.1f}")
            for chip in chips:
                l, t, r, b = chip["box"]
                if r - l < TARGET - 0.01 or b - t < TARGET - 0.01 or abs(t - st) > 0.5 or abs(b - sb) > 0.5:
                    failures.append(f"{name}: {chip['name']} is {chip['box']}, the strip {popup['strip']}")
                linked = "skipped" not in chip["state"] and chip["state"].strip() != "chip"
                if linked != (chip["tag"] == "a") or linked and not re.fullmatch(r"/task/[0-9a-f-]{36}", chip["href"] or ""):
                    failures.append(f"{name}: {chip['name']} ({chip['state']}) is <{chip['tag']} href={chip['href']}>")
            for a, b in zip(chips, chips[1:]):
                if abs(b["box"][0] - a["box"][2]) > 0.05:
                    failures.append(f"{name}: {a['name']} ends at {a['box'][2]:.2f}, {b['name']} starts at {b['box'][0]:.2f}")
            misses = page.evaluate("""([top, bottom, wide]) => {
                const misses = [];
                for (let x = 0.5; x < wide; x += 2) {
                    for (const y of [top + 1, (top + bottom) / 2, bottom - 1]) {
                        if (!document.elementFromPoint(x, y)?.closest('.popup .chip')) misses.push([x, y]);
                    }
                }
                return misses;
            }""", [st, sb, popup["wide"]])
            if misses:
                failures.append(f"{name}: {len(misses)} points of the strip take no task, first {misses[:3]}")
            close(page)
        # Into the popup over Many, onto a link: it lights up, and opens its task.
        popup = point_at(page, "Many", 0.5)
        l, t, r, b = stage_box(page, "Many")
        x, y = (l + r) / 2, popup["strip"][1] + 40
        page.mouse.move(x, y, steps=5)
        UNDER = """([x, y]) => {
            const chip = document.elementFromPoint(x, y).closest('.chip');
            return {href: chip.getAttribute('href'), name: chip.textContent, lit: getComputedStyle(chip).backgroundColor,
                    rest: getComputedStyle(document.querySelector('.page:not([hidden]) .popup')).backgroundColor};
        }"""
        under = page.evaluate(UNDER, [x, y])
        if under["href"] is None:
            x += TARGET
            page.mouse.move(x, y)
            under = page.evaluate(UNDER, [x, y])
        if under["lit"] == under["rest"]:
            failures.append(f"hovered, {under['name']} stays {under['lit']}")
        page.mouse.click(x, y)
        page.wait_for_function("(href) => location.pathname === href", arg=under["href"])
        print(f"  clicked {under['name']}: {page.url}")
    finally:
        page.close()
        shell.PIPELINES = global_pipelines
    assert not failures, "\n".join(failures)

# Each task's name in the popup: its state, the color its name is drawn in (with the opacity it is
# drawn at), whether anything is drawn along its edge, and its ground over the popup's.
NAME_COLORS = """() => {
    const popup = document.querySelector('.page:not([hidden]) .popup');
    return {popup: getComputedStyle(popup).backgroundColor,
            chips: [...popup.querySelectorAll('.track > .chip')].map(chip => {
                const name = chip.querySelector('span');
                const edge = ['::before', '::after'].map(at => getComputedStyle(chip, at).content);
                return {name: name.textContent, state: chip.className.replace('chip', '').trim(),
                        at: chip.classList.contains('at'), color: getComputedStyle(name).color,
                        opacity: Number(getComputedStyle(name).opacity), edge,
                        ground: getComputedStyle(chip).backgroundColor};
            })};
}"""


def rgba(css):
    """A computed color, rgb(), rgba() or color(srgb …), as red, green, blue (0 to 1) and alpha."""
    r, g, b, *alpha = [float(n) for n in re.findall(r"[\d.]+", css.replace("srgb", ""))]
    if not css.startswith("color("):
        r, g, b = r / 255, g / 255, b / 255
    return r, g, b, alpha[0] if alpha else 1.0


def over(top, ground):
    """Color `top` (r, g, b, alpha) laid over opaque `ground` (r, g, b)."""
    *rgb, alpha = top
    return tuple(alpha * c + (1 - alpha) * g for c, g in zip(rgb, ground))


def luminance(rgb):
    """WCAG's relative luminance of an opaque color (r, g, b, 0 to 1)."""
    lin = [c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4 for c in rgb]
    return 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2]


def contrast(a, b):
    """WCAG's contrast ratio between two opaque colors (r, g, b, 0 to 1)."""
    high, low = sorted((luminance(a), luminance(b)), reverse=True)
    return (high + 0.05) / (low + 0.05)


def hue_of(rgb):
    """Which of the states' colors `rgb` (0 to 1) reads as: green (passed), red (failed), sky blue
    (queued), royal blue (running), black or gray (neither: disabled, or nothing to show)."""
    hue, _, _ = colorsys.rgb_to_hls(*rgb)
    hue *= 360
    if max(rgb) - min(rgb) < 0.05:
        return "black" if max(rgb) < 0.1 else "gray"
    if 90 <= hue < 160:
        return "green"
    if hue < 20 or hue >= 340:
        return "red"
    if 195 <= hue < 215:
        return "sky blue"
    if 218 <= hue < 240:
        return "royal blue"
    return "other"


# What each state's name reads as in the popup, by color scheme. A disabled one, skipped or
# cancelled, is black, but on the dark ground black cannot be read: there it is gray, no blue.
HUES = {
    "dark": {"pass": "green", "fail": "red", "pending": "sky blue", "running": "royal blue",
             "skipped": "gray", "cancelled": "gray", "": "gray"},
    "light": {"pass": "green", "fail": "red", "pending": "sky blue", "running": "royal blue",
              "skipped": "black", "cancelled": "black", "": "gray"},
}


def popup_names_are_colored_by_state(browser, base):
    """In the popup each task's name is drawn in its state's color: passed green, failed red,
    queued (pending) sky blue, disabled (skipped) black where black reads and gray on the dark
    ground, none muted gray; a carried one faded. A running task's place is filled with running's
    royal blue, solid, its name white on it, so it never reads as queued's sky blue. Nothing is
    drawn along a task's edge any more. Each name but a carried one reads, 4.5:1 or more against
    its ground, in dark and in light, and so does the one lit up under the pointer along the stage,
    whose ground lights up; hovered in the popup, a task's ground lights up too, its name still in
    its state's color, while a running one's stays its royal blue."""
    global_pipelines = shell.PIPELINES
    failures = []
    try:
        for scheme in ("dark", "light"):
            page = packed_page(browser, base, 1280, 800, scheme=scheme)
            try:
                point_at(page, "Forty", 0.5)
                drawn = page.evaluate(NAME_COLORS)
                ground = rgba(drawn["popup"])[:3]
                seen = {}
                for chip in drawn["chips"]:
                    where = f"{scheme}: {chip['name']} ({chip['state']})"
                    state = chip["state"].split(" ")[0] if chip["state"] else ""
                    lit = over(rgba(chip["ground"]), ground)
                    color = over(rgba(chip["color"]), lit)
                    want = HUES[scheme][state]
                    faded = "carried" in chip["state"]
                    if state == "running":
                        # Filled with running's blue, its name white on it.
                        if hue_of(lit) != "royal blue":
                            failures.append(f"{where}: its ground is {chip['ground']}, not royal blue")
                        if not faded:
                            seen.setdefault(state, lit)
                        want = "gray"
                    elif not chip["at"] and lit != ground:
                        failures.append(f"{where}: its ground is {chip['ground']}, not the popup's")
                    elif not faded:
                        seen.setdefault(state, color)
                    if hue_of(color) != want:
                        failures.append(f"{where}: its name is {chip['color']}, not {want}")
                    if chip["edge"] != ["none", "none"]:
                        failures.append(f"{where}: something is drawn along its edge, {chip['edge']}")
                    if faded != (chip["opacity"] < 1):
                        failures.append(f"{where}: its name's opacity is {chip['opacity']}")
                    if chip["at"] and lit == ground:
                        failures.append(f"{where}: under the pointer along the stage, its ground stays {chip['ground']}")
                    if not faded and contrast(color, lit) < 4.5:
                        failures.append(f"{where}: {chip['color']} on {lit} is {contrast(color, lit):.2f}:1")
                if not {"pass", "fail", "running", "pending", "skipped"} <= seen.keys():
                    failures.append(f"{scheme}: the popup shows only {set(seen)}")
                # Running's blue fill is the deeper of the two, queued's name the lighter sky blue.
                elif luminance(seen["running"]) >= luminance(seen["pending"]):
                    failures.append(f"{scheme}: running's fill {seen['running']} is no deeper than queued's {seen['pending']}")
                for state, color in seen.items():
                    print(f"  {scheme}: {state or 'none'} reads as {hue_of(color)}, {contrast(color, ground):.1f}:1")
                # Each state's name lit up in the popup, hovered, still reads in its color.
                for state in ("pass", "fail", "running", "pending"):
                    box = page.evaluate("""(state) => {
                        const chip = [...document.querySelectorAll('.page:not([hidden]) .popup .track > a.chip')]
                            .find(chip => chip.classList.contains(state) && !chip.classList.contains('carried')
                                && chip.getBoundingClientRect().left >= 0 && chip.getBoundingClientRect().right <= innerWidth);
                        const r = chip.getBoundingClientRect();
                        return [r.left, r.top, r.right, r.bottom];
                    }""", state)
                    page.mouse.move((box[0] + box[2]) / 2, box[3] - 4, steps=4)
                    lit = page.evaluate("""([x, y]) => {
                        const chip = document.elementFromPoint(x, y).closest('.chip');
                        return {state: chip.className, color: getComputedStyle(chip.querySelector('span')).color,
                                ground: getComputedStyle(chip).backgroundColor};
                    }""", [(box[0] + box[2]) / 2, box[3] - 4])
                    ground_lit = over(rgba(lit["ground"]), ground)
                    color = over(rgba(lit["color"]), ground_lit)
                    where = f"{scheme}: hovered {lit['state']}"
                    if state == "running":
                        if hue_of(ground_lit) != "royal blue":
                            failures.append(f"{where}: its ground is {lit['ground']}, not royal blue")
                    elif ground_lit == ground:
                        failures.append(f"{where}: its ground stays {lit['ground']}")
                    hovered = "gray" if state == "running" else HUES[scheme][state]
                    if hue_of(color) != hovered or contrast(color, ground_lit) < 4.5:
                        failures.append(f"{where}: {lit['color']} on {lit['ground']}, {contrast(color, ground_lit):.2f}:1")
                    print(f"  {where}: {lit['color']} on {lit['ground']}, {contrast(color, ground_lit):.1f}:1")
                close(page)
            finally:
                page.close()
    finally:
        shell.PIPELINES = global_pipelines
    assert not failures, "\n".join(failures)


# Records whether each contextmenu event's default was prevented, once the page has handled it.
MENUS = """() => {
    window.__menus = [];
    if (!window.__hearsMenus) window.addEventListener('contextmenu', e => window.__menus.push(e.defaultPrevented));
    window.__hearsMenus = true;
}"""
# Which stage the popup names, or null while it is hidden.
POPUP_STAGE = """() => {
    const popup = document.querySelector('.page:not([hidden]) .popup');
    return !popup.hidden && popup.checkVisibility() ? popup.querySelector('.counts b').textContent : null;
}"""


def right_click(page, name, across=0.5, run=2):
    l, t, r, b = stage_box(page, name, run)
    page.mouse.click(l + (r - l) * across, (t + b) / 2, button="right")
    page.wait_for_timeout(50)


def hovering_opens_no_popup(browser, base):
    """Moved over a packed stage, anywhere along it, and resting there, the pointer opens no popup:
    only a right click does."""
    global_pipelines = shell.PIPELINES
    page = packed_page(browser, base, 1280, 800)
    failures = []
    try:
        for name in ("Six", "Forty", "Many", "Thousand", "Huge"):
            l, t, r, b = stage_box(page, name)
            for across in (0.02, 0.5, 0.98):
                page.mouse.move(l + (r - l) * across, (t + b) / 2, steps=5)
                page.wait_for_timeout(150)
                if (now := page.evaluate(POPUP_STAGE)) is not None:
                    failures.append(f"hovering {name} {across:.0%} across, the popup shows {now}")
        page.wait_for_timeout(SETTLE_MS)
        if (now := page.evaluate(POPUP_STAGE)) is not None:
            failures.append(f"after hovering, the popup shows {now}")
    finally:
        page.close()
        shell.PIPELINES = global_pipelines
    assert not failures, "\n".join(failures)


def a_right_click_opens_the_popup(browser, base):
    """A right click on a packed stage opens its popup in place of the browser's menu. It stays with
    the pointer gone from both it and the stage, scrubbing along the stage, or over another stage,
    and its tasks still open their pages. Escape closes it, and so does a press anywhere else or a
    click on a stage, which opens its results; a right click on another stage moves it there, a
    hover over another stage leaves it be. A right click on the stage it shows keeps the same popup,
    made once. A right click anywhere but a packed stage leaves the browser's menu alone."""
    global_pipelines = shell.PIPELINES
    page = packed_page(browser, base, 1280, 800)
    failures = []

    def expect(what, want):
        page.wait_for_timeout(SETTLE_MS)
        if (now := page.evaluate(POPUP_STAGE)) != want:
            failures.append(f"{what}: the popup shows {now}, not {want}")

    try:
        page.evaluate(MENUS)
        right_click(page, "Many")
        if page.evaluate("() => window.__menus") != [True]:
            failures.append(f"right-clicked, the browser's menu was {page.evaluate('() => window.__menus')}")
        expect("right-clicked Many", "Many")
        page.mouse.move(5, 300, steps=5)
        expect("the pointer gone", "Many")
        # Along the stage, then off it: still there.
        l, t, r, b = stage_box(page, "Many")
        page.mouse.move(l + 2, (t + b) / 2, steps=5)
        page.mouse.move(r - 2, (t + b) / 2, steps=20)
        page.mouse.move(r + 300, b + 300, steps=5)
        expect("scrubbed and left", "Many")
        # Over another stage: still Many's.
        l, t, r, b = stage_box(page, "Thousand")
        page.mouse.move((l + r) / 2, (t + b) / 2, steps=5)
        expect("hovering Thousand", "Many")
        page.keyboard.press("Escape")
        expect("Escape", None)
        # A press elsewhere, on nothing that opens anything, closes it.
        right_click(page, "Many")
        expect("right-clicked again", "Many")
        nowhere = page.evaluate("""() => {
            for (let y = innerHeight - 1; y > 0; y -= 7) for (let x = innerWidth - 1; x > 0; x -= 31) {
                const at = document.elementFromPoint(x, y);
                if (at && !at.closest('a, button, .popup, [role=row], .tabs, header, input, summary')) return [x, y];
            }
        }""")
        page.mouse.click(*nowhere)
        expect(f"a press at {nowhere}", None)
        # A right click on another stage moves it; a hover over a third leaves it be.
        right_click(page, "Many")
        right_click(page, "Thousand")
        expect("right-clicked Thousand after Many", "Thousand")
        page.mouse.move(5, 300, steps=5)
        expect("Thousand, the pointer gone", "Thousand")
        l, t, r, b = stage_box(page, "Forty")
        page.mouse.move((l + r) / 2, (t + b) / 2, steps=5)
        expect("hovering Forty", "Thousand")
        # Right-clicked on the stage it shows: the same popup, its tasks made once.
        right_click(page, "Forty")
        expect("right-clicked Forty", "Forty")
        page.evaluate("() => document.querySelector('.page:not([hidden]) .popup .track > .chip').__mark = 1")
        right_click(page, "Forty", 0.6)
        kept = page.evaluate("() => document.querySelector('.page:not([hidden]) .popup .track > .chip').__mark === 1")
        if not kept:
            failures.append("right-clicked again on its stage, the popup was made anew")
        # From the stage into the popup, onto one of its tasks: it opens the task's page.
        page.mouse.move(5, 300, steps=5)
        expect("right-clicked twice, then left", "Forty")
        popup = page.evaluate(POPUP)
        link = next(chip for chip in popup["chips"]
                    if chip["tag"] == "a" and chip["box"][0] >= 0 and chip["box"][2] <= popup["wide"])
        l, t, r, b = link["box"]
        sl, st, sr, sb = stage_box(page, "Forty")
        page.mouse.move((sl + sr) / 2, (st + sb) / 2, steps=5)
        page.mouse.move((l + r) / 2, b - 4, steps=10)
        page.wait_for_timeout(SETTLE_MS)
        popup = page.evaluate(POPUP)
        link = next(chip for chip in popup["chips"] if chip["box"][0] <= (l + r) / 2 <= chip["box"][2])
        page.mouse.click((l + r) / 2, b - 4)
        page.wait_for_function("(href) => location.pathname === href", arg=link["href"])
        print(f"  from the stage into the popup, clicked {link['name']}: {page.url}")
        page.go_back()
        page.wait_for_selector(".grid a.bar")
        # Off a packed stage, the browser's menu is left alone.
        page.evaluate(MENUS)
        l, t, r, b = stage_box(page, "Pair")
        page.mouse.click(5, (t + b) / 2, button="right")
        page.keyboard.press("Escape")
        if page.evaluate("() => window.__menus") != [False]:
            failures.append(f"right-clicked off the stages, the browser's menu was {page.evaluate('() => window.__menus')}")
        expect("right-clicked off the stages", None)
        # A click on a stage opens its results, and the popup goes.
        right_click(page, "Many")
        l, t, r, b = stage_box(page, "Thousand")
        page.mouse.click((l + r) / 2, (t + b) / 2)
        page.wait_for_function("() => location.search.startsWith('?run=')")
        expect("clicked Thousand", None)
        # So does a click on the stage it shows.
        page.go_back()
        page.wait_for_function("() => !location.search")
        right_click(page, "Many")
        l, t, r, b = stage_box(page, "Many")
        page.mouse.click((l + r) / 2, (t + b) / 2)
        page.wait_for_function("() => location.search.startsWith('?run=')")
        expect("clicked Many", None)
    finally:
        page.close()
        shell.PIPELINES = global_pipelines
    assert not failures, "\n".join(failures)


# The popup's tasks drawn now, in order: each one's name and its left and right edges.
SEEN_CHIPS = """() => [...document.querySelectorAll('.page:not([hidden]) .popup .track > .chip')].map(chip => {
    const r = chip.getBoundingClientRect();
    return [chip.querySelector('span').textContent, r.left, r.right];
})"""
# Records whether each wheel over the page had its default prevented, and how far the page scrolled.
WHEELS = """() => {
    window.__wheels = [];
    if (!window.__hearsWheels) window.addEventListener('wheel', e => window.__wheels.push(e.defaultPrevented));
    window.__hearsWheels = true;
}"""
PAGE_SCROLL = """() => [scrollX, scrollY, ...[...document.querySelectorAll('main')].map(main => main.scrollTop)]"""


def the_wheel_scrolls_the_popup(browser, base):
    """Over the popup the wheel moves its tasks along, not the page: down (or right, on a trackpad)
    to later tasks, up to earlier ones, as far as they reach either way, with tasks drawn edge to
    edge across the window wherever it stops, and the popup stays open. Where every task fits it
    stays at its start. Back on the stage, the tasks glide back to the one under the pointer."""
    global_pipelines = shell.PIPELINES
    page = packed_page(browser, base, 1280, 800, reduced_motion="reduce")
    failures = []

    def wheel(dx, dy):
        page.mouse.wheel(dx, dy)
        page.wait_for_timeout(150)
        return page.evaluate(POPUP)

    def covered(where):
        chips = page.evaluate(SEEN_CHIPS)
        seen = [c for c in chips if c[2] > 0 and c[1] < 1280]
        if not seen or seen[0][1] > 0.5 or seen[-1][2] < 1280 - 0.5 and seen[-1] is not chips[-1]:
            failures.append(f"{where}: the tasks drawn span {seen[:1]}..{seen[-1:]}")
        for a, b in zip(seen, seen[1:]):
            if abs(b[1] - a[2]) > 0.05:
                failures.append(f"{where}: {a[0]} ends at {a[2]:.2f}, {b[0]} starts at {b[1]:.2f}")
        return seen

    try:
        page.evaluate(WHEELS)
        scrolled = page.evaluate(PAGE_SCROLL)
        l, t, r, b = stage_box(page, "Thousand")
        y = (t + b) / 2
        popup = point_at(page, "Thousand", 0.1)
        page.mouse.move(l + (r - l) * 0.1, popup["strip"][1] + 30, steps=5)
        page.wait_for_timeout(50)
        start = page.evaluate(POPUP)["shift"]
        first = covered("in the popup")[0][0]
        on = wheel(0, 300)
        if not on["shown"] or abs(on["shift"] - (start - 300)) > 0.5:
            failures.append(f"down 300px from {start}: the popup is {on['shown']} at {on['shift']}")
        now = covered("down 300px")[0][0]
        if int(now.split("_")[1]) <= int(first.split("_")[1]):
            failures.append(f"down 300px, the first task shown went from {first} to {now}")
        back = wheel(0, -100)
        if abs(back["shift"] - (on["shift"] + 100)) > 0.5:
            failures.append(f"up 100px from {on['shift']}: {back['shift']}")
        side = wheel(200, 0)
        if abs(side["shift"] - (back["shift"] - 200)) > 0.5:
            failures.append(f"right 200px from {back['shift']}: {side['shift']}")
        # As far as the tasks go, and no further.
        top = wheel(0, -100000)
        if top["shift"] != 0:
            failures.append(f"all the way up: {top['shift']}")
        covered("at the start")
        for _ in range(4):
            end = wheel(0, 100000)
        seen = covered("at the end")
        if seen[-1][0] != "thousand_999" or abs(seen[-1][2] - 1280) > 1:
            failures.append(f"all the way down the last task drawn is {seen[-1]}")
        further = wheel(0, 300)
        if further["shift"] != end["shift"]:
            failures.append(f"past the end it went from {end['shift']} to {further['shift']}")
        print(f"  Thousand: {start:.0f}px, down 300 to {on['shift']:.0f}, up 100 to {back['shift']:.0f}, "
              f"right 200 to {side['shift']:.0f}, its ends 0 and {end['shift']:.0f}")
        if not further["shown"]:
            failures.append("wheeled, the popup closed")
        wheels = page.evaluate("() => window.__wheels")
        if not wheels or not all(wheels):
            failures.append(f"over the popup, the wheel's default went {wheels}")
        if page.evaluate(PAGE_SCROLL) != scrolled:
            failures.append(f"the page scrolled from {scrolled} to {page.evaluate(PAGE_SCROLL)}")
        # Back on the stage: the task under the pointer, under it again.
        x = l + (r - l) * 0.5
        page.mouse.move(l + (r - l) * 0.1, popup["strip"][1] + 30)
        page.mouse.move(x, y, steps=5)
        page.wait_for_timeout(150)
        again = page.evaluate(POPUP)
        al, _, ar, _ = again["atBox"] or (0, 0, 0, 0)
        if not again["shown"] or not al - 0.5 <= x <= ar + 0.5:
            failures.append(f"back on the stage at {x:.1f}, {again['at']} is at {al:.1f}..{ar:.1f}")
        print(f"  back on the stage at {x:.0f}px: {again['at']} under it")
        close(page)
        # Every task of Forty fits: the wheel leaves them at their start, and the popup open.
        popup = point_at(page, "Forty", 0.5)
        l, t, r, b = stage_box(page, "Forty")
        page.mouse.move((l + r) / 2, popup["strip"][1] + 30, steps=5)
        for dy in (300, -300):
            fits = wheel(0, dy)
            if not fits["shown"] or fits["shift"] != 0:
                failures.append(f"Forty, wheeled {dy}px: the popup is {fits['shown']} at {fits['shift']}")
    finally:
        page.close()
        shell.PIPELINES = global_pipelines
    assert not failures, "\n".join(failures)


# Stage `name`'s section of the results: open or not, its table shown, and its top against main's.
SECTION = """(name) => {
    const part = document.getElementById('stage-' + name);
    if (!part) return null;
    const main = part.closest('main').getBoundingClientRect();
    const box = part.getBoundingClientRect();
    return {open: part.open, table: part.querySelector('table').checkVisibility(),
            top: box.top - main.top, inView: box.top >= main.top - 1 && box.top < main.bottom - 40};
}"""


def a_packed_stage_opens_its_place_in_the_results(browser, base):
    """Clicking a packed stage opens its run's results at that stage: the URL names it (#stage-),
    and its section is open and in view. Every stage's section closes and opens again from its
    heading, a 24px target or more. A stage's # link opens it and goes to it, closed or not; back
    goes back. Opened cold, a URL naming a stage far down opens there; one naming none opens at
    the top with every stage open."""
    global_pipelines = shell.PIPELINES
    shell.PIPELINES = {"packed": shell.part("Pipeline", packed()),
                       "many_stages": shell.part("Pipeline", body())}
    page = browser.new_page(viewport={"width": 1280, "height": 600})
    failures = []
    try:
        settle(page, f"{base}/pipeline/packed", ".grid a.bar")
        bar = page.locator(f'.page:not([hidden]) .grid a.bar[href$="#stage-Thousand"][href*="{packed_run_id(2)}"]')
        bar.click()
        page.wait_for_url(f"**/pipeline/packed?run={packed_run_id(2)}#stage-Thousand")
        page.wait_for_timeout(300)
        section = page.evaluate(SECTION, "Thousand")
        if not section or not section["open"] or not section["inView"]:
            failures.append(f"the stage clicked shows as {section}")
        # Each stage closes and opens again from its heading.
        for name, _ in PACKED_STAGES:
            summary = page.locator(f"#stage-{name} > summary")
            box = summary.bounding_box()
            if box["height"] < TARGET - 0.5:
                failures.append(f"{name}'s heading is {box['height']}px tall")
            summary.click(position={"x": 4, "y": box["height"] / 2})
            closed = page.evaluate(SECTION, name)
            summary.click(position={"x": 4, "y": box["height"] / 2})
            opened = page.evaluate(SECTION, name)
            if closed["open"] or closed["table"] or not opened["open"] or not opened["table"]:
                failures.append(f"{name}: closed {closed}, opened again {opened}")
        # Its # link, with the stage closed, opens it and goes there.
        page.locator("#stage-Lone > summary").click(position={"x": 4, "y": 8})
        page.locator("#stage-Thousand > summary").click(position={"x": 4, "y": 8})
        page.locator("#stage-Thousand a.anchor").click()
        page.wait_for_url("**#stage-Thousand")
        page.locator("#stage-Lone a.anchor").click()
        page.wait_for_url("**#stage-Lone")
        page.wait_for_timeout(200)
        section = page.evaluate(SECTION, "Lone")
        if not section["open"] or not section["inView"]:
            failures.append(f"Lone's # link left it {section}")
        page.go_back()
        page.wait_for_url("**#stage-Thousand")
        page.go_back()
        page.wait_for_url(f"**/pipeline/packed")
        if not page.locator(".page:not([hidden]) main:not([hidden]) .grid a.bar").first.is_visible():
            failures.append("back from the results, the grid does not show")
        # Opened cold, far down a run of 41 stages.
        far = "VerifyEverythingInStep35"
        settle(page, f"{base}/pipeline/many_stages?run={run_id(2)}#stage-{far}", f"#stage-{far}")
        section = page.evaluate(SECTION, far)
        if not section["open"] or not section["inView"] or section["top"] < 200 - 600:
            failures.append(f"opened cold at {far}: {section}")
        if page.evaluate(SECTION, "VerifyEverythingInStep00")["inView"]:
            failures.append(f"opened cold at {far}, the first stage still shows")
        settle(page, f"{base}/pipeline/many_stages?run={run_id(2)}", "#stage-VerifyEverythingInStep00")
        parts = page.evaluate("[...document.querySelectorAll('.page:not([hidden]) details.part')].map(d => d.open)")
        top = page.evaluate(SECTION, "VerifyEverythingInStep00")
        if parts != [True] * STAGES or not top["inView"]:
            failures.append(f"opened with no stage named: {parts.count(True)} of {len(parts)} open, the first {top}")
    finally:
        page.close()
        shell.PIPELINES = global_pipelines
    assert not failures, "\n".join(failures)


# Each visible cell's and packed stage's height, and the tops of the rows' run ids.
ROW_HEIGHTS = """() => {
    const scope = '.page:not([hidden]) main:not([hidden]) .grid';
    const shown = [...document.querySelectorAll(`${scope} :is(a.cell, span.cell, a.bar)`)].filter(e => e.checkVisibility());
    return {heights: [...new Set(shown.map(e => Math.round(e.getBoundingClientRect().height * 100) / 100))],
            tops: [...document.querySelectorAll(`${scope} .run a`)].map(a => a.closest('.run').getBoundingClientRect().top)};
}"""


def run_rows_are_24px_tall(browser, base):
    """With a mouse, each run's row is 24px tall, every cell and packed stage in it the row's whole
    height, rows 3px apart; on a touch screen, 44 (see tap_targets.py)."""
    failures = []
    for name in ("many_stages", "big_ish"):
        for width in (768, 1440):
            page = browser.new_page(viewport={"width": width, "height": 800})
            settle(page, f"{base}/pipeline/{name}", ".grid .run a")
            rows = page.evaluate(ROW_HEIGHTS)
            steps = {round(b - a, 2) for a, b in zip(rows["tops"], rows["tops"][1:])}
            if rows["heights"] != [TARGET] or steps != {TARGET + 3}:
                failures.append(f"{name} {width}px: cells {rows['heights']}px tall, rows {steps}px apart")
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
    global_pipelines = shell.PIPELINES
    shell.PIPELINES = {
        "red": shell.part("Pipeline", flicker_pipeline("red", RED_STAGES, 3)),
        "blue": shell.part("Pipeline", flicker_pipeline("blue", BLUE_STAGES, 1)),
    }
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
        shell.PIPELINES = global_pipelines


def a_run_opened_while_another_tab_loads_shows(browser, base):
    """While a tab's pipeline is still loading, the grid on screen stays, and its run ids still
    open their results: the URL is back on the pipeline shown, now with a run."""
    global_pipelines = shell.PIPELINES
    shell.PIPELINES = {
        "red": shell.part("Pipeline", flicker_pipeline("red", RED_STAGES, 3)),
        "blue": shell.part("Pipeline", flicker_pipeline("blue", BLUE_STAGES, 1)),
    }
    shell.RELEASED.clear()
    page = browser.new_page(viewport={"width": 1280, "height": 800})
    try:
        page.goto(f"{base}/pipeline/red", wait_until="domcontentloaded")
        page.wait_for_selector(".grid .cell")
        page.locator("nav.tabs a.tab", has_text=re.compile(r"^blue$")).click()
        page.wait_for_url(re.compile(r"/pipeline/blue$"))
        # Blue is held back: red's grid is still up, and its run ids still links.
        link = page.locator("main:not([hidden]) .grid .run a").first
        href = link.get_attribute("href")
        link.click()
        page.wait_for_url(re.compile(r"\?run="))
        assert page.url.endswith(href), page.url
        page.wait_for_timeout(300)
        shows = page.evaluate("""() => ({
            results: [...document.querySelectorAll('main .totals')].some(e => e.checkVisibility()),
            grid: [...document.querySelectorAll('main .grid')].some(e => e.checkVisibility()),
        })""")
        assert shows == {"results": True, "grid": False}, f"at {href} the page shows {shows}"
    finally:
        shell.RELEASED.set()
        page.close()
        shell.PIPELINES = global_pipelines


# What the pipeline page on screen shows: its notices and "Loading…", whether a grid and New Run
# are up, its tabs (sorted) and the current one.
PAGE_SHOWS = """() => {
    const page = document.querySelector('.page:not([hidden])');
    // The document's frame, until the app starts.
    if (!page) {
        return null;
    }
    const shown = e => e.getClientRects().length > 0;
    const all = selector => [...page.querySelectorAll(selector)].filter(shown);
    return {
        notices: all('main .notice').map(e => e.textContent),
        loading: all('.empty').length,
        grid: all('main:not([hidden]) > .grid').length,
        new_run: all('button').filter(b => b.textContent === 'New Run').length,
        tabs: all('.tab').map(e => e.textContent).sort(),
        current: all('.tab.current').map(e => e.textContent),
    };
}"""

# Hands the page's stream a snapshot, as the boss sends one when it opens the stream again.
SEND = """(data) => window.__btStream.dispatchEvent(new MessageEvent('message', {data}))"""


def page_shows(page, want, what):
    """Waits for the pipeline page to show `want` (see PAGE_SHOWS), failing with what it shows."""
    shows = None
    for _ in range(50):
        shows = page.evaluate(PAGE_SHOWS)
        if shows == want:
            return
        page.wait_for_timeout(100)
    raise AssertionError(f"{what}: showed {shows}, not {want}")


def missing(name, tabs):
    return {"notices": [f"no pipeline named {name}"], "loading": 0, "grid": 0, "new_run": 0,
            "tabs": tabs, "current": []}


def grid_of(name, tabs):
    return {"notices": [], "loading": 0, "grid": 1, "new_run": 1, "tabs": tabs, "current": [name]}


def a_run_draws_the_pipedef_it_ran(browser, base):
    """A branch run's row is the pipedef that run ran: its own tasks, no empty slots of the
    pipedef as it is now, and none of its tasks missing. A disabled task of that run is skipped
    and a link, not a missing column. At 1280px, 320px and 390px the page does not scroll
    sideways, and a phone's run cell is 44px tall."""
    master = {
        "name": "Soundscrape",
        "sandbox": None,
        "tasks": [
            {"name": name, "worker": None, "labels": ["x86"], "image": None, "vm": None,
             "arch": None, "timeout": None, "sandbox": None, "needs": [], "secrets": [],
             "disabled": False}
            for name in ("python_a", "python_b", "shared")
        ],
    }
    branch_tasks = [
        {"id": "aaaaaaaa-0000-4000-8000-000000000001", "name": "rust_a", "state": "pass",
         "started": 1_000, "ended": 2_000, "carried_from": None, "tests": None, "disabled": False},
        {"id": "aaaaaaaa-0000-4000-8000-000000000002", "name": "shared", "state": "pass",
         "started": 1_000, "ended": 2_000, "carried_from": None, "tests": None, "disabled": False},
        {"id": "aaaaaaaa-0000-4000-8000-000000000003", "name": "rust_off", "state": "skipped",
         "started": None, "ended": None, "carried_from": None, "tests": None, "disabled": True},
        {"id": "aaaaaaaa-0000-4000-8000-000000000004", "name": "rust_b", "state": "fail",
         "started": 1_000, "ended": 2_000, "carried_from": None, "tests": None, "disabled": False},
    ]
    master_run_tasks = [
        {"id": f"bbbbbbbb-0000-4000-8000-{i:012x}", "name": name, "state": "pass",
         "started": 1_000, "ended": 2_000, "carried_from": None, "tests": None, "disabled": False}
        for i, name in enumerate(("python_a", "python_b", "shared"))
    ]
    snapshot = {
        "name": "branchy",
        "pipelines": ["branchy"],
        "pipeline": {"Ok": {"stages": [master], "sandboxes": {}}},
        "runs": [
            {"id": "aaaaaaaa-0000-4000-8000-000000000000", "pipeline": "branchy", "state": "fail",
             "commit": {"sha": "abc1234", "branch": "rust-soundscrape-rewrite"},
             "stages": [{"name": "Soundscrape", "tasks": branch_tasks}]},
            {"id": "bbbbbbbb-0000-4000-8000-000000000000", "pipeline": "branchy", "state": "pass",
             "commit": {"sha": "def5678", "branch": "master"},
             "stages": [{"name": "Soundscrape", "tasks": master_run_tasks}]},
        ],
    }
    saved = dict(shell.PIPELINES)
    shell.PIPELINES = {"branchy": shell.part("Pipeline", snapshot)}
    failures = []
    try:
        for width, height in ((1280, 800), (320, 640), (390, 844)):
            page = browser.new_page(viewport={"width": width, "height": height})
            try:
                page.goto(f"{base}/pipeline/branchy")
                page.wait_for_selector(".grid .run a")
                page.wait_for_timeout(200)
                seen = page.evaluate("""() => {
                    const header = [...document.querySelectorAll('.grid .head .task span')].map(s => s.textContent);
                    const rows = [...document.querySelectorAll('.grid [role=row]:not(.head)')].map(row => {
                        const cells = [...row.querySelectorAll('.cell, .bar')].filter(c => c.checkVisibility());
                        return {
                            titles: cells.map(c => c.getAttribute('title') || c.getAttribute('aria-label') || ''),
                            hrefs: cells.map(c => c.getAttribute('href') || ''),
                            empty: cells.filter(c => c.tagName === 'SPAN' && !c.className.includes('skipped') && !c.className.includes('pass') && !c.className.includes('fail')).length,
                            stages: row.getAttribute('data-stages'),
                        };
                    });
                    return {
                        header,
                        rows,
                        overflow: document.documentElement.scrollWidth > document.documentElement.clientWidth + 1,
                    };
                }""")
                if seen["header"] != ["python_a", "python_b", "shared"]:
                    failures.append(f"{width}px: header {seen['header']}")
                if seen["overflow"]:
                    failures.append(f"{width}px: the page scrolls sideways")
                if len(seen["rows"]) != 2:
                    failures.append(f"{width}px: {len(seen['rows'])} rows")
                    continue
                branch, master_row = seen["rows"]
                titles = " ".join(branch["titles"])
                if "python_a" in titles or "python_b" in titles:
                    failures.append(f"{width}px: branch row shows master's tasks: {branch['titles']}")
                if width > 640:
                    for name in ("rust_a", "shared", "rust_off", "rust_b"):
                        if not any(name in t for t in branch["titles"]):
                            failures.append(f"{width}px: branch row lacks {name}: {branch['titles']}")
                    if branch["empty"]:
                        failures.append(f"{width}px: branch row has {branch['empty']} empty slots")
                    if not any("/task/aaaaaaaa-0000-4000-8000-000000000003" in h for h in branch["hrefs"]):
                        failures.append(f"{width}px: disabled rust_off is no link")
                    master_titles = " ".join(master_row["titles"])
                    if "rust_a" in master_titles or "rust_b" in master_titles:
                        failures.append(f"{width}px: master row shows branch tasks: {master_row['titles']}")
                    if not any("python_a" in t for t in master_row["titles"]):
                        failures.append(f"{width}px: master row lacks python_a: {master_row['titles']}")
                else:
                    # One stage fits a finger at 320px, so the phone shows that stage's cell.
                    # The first cell in the row may be hidden: a phone shows the one most in need.
                    cell = page.locator(".grid [role=row]:not(.head) .most").first
                    box = cell.bounding_box()
                    if not box or box["height"] < 44:
                        failures.append(f"{width}px: stage cell {box}")
                    if not any("rust_b" in t for t in branch["titles"]):
                        failures.append(f"{width}px: branch row lacks rust_b: {branch['titles']}")
            finally:
                page.close()
    finally:
        shell.PIPELINES.clear()
        shell.PIPELINES.update(saved)
    assert not failures, "\n".join(failures)




def a_run_with_many_stages_does_not_vanish(browser, base):
    """A run with hundreds of stages (like soundslurp's 363-stage run 998a32: Build(7), Test(17),
    Soundscrape(4), plus 360 single-task stages) cannot fit 4px stage gaps inside a desktop row.
    Before, each single-task column was under 4px wide so padding-left: 4px left 0px of content-box
    and 360 stages vanished into blank space. Instead the row packs all of its tasks into one
    full-width bar linking to the run's results, with tiles no wider than they are tall."""
    task_def = {
        "worker": None, "labels": ["x86"], "image": None, "vm": None, "arch": None,
        "timeout": None, "sandbox": None, "needs": [], "secrets": [], "disabled": False,
    }
    header_stages = [
        {"name": "Build", "sandbox": None, "tasks": [{"name": f"b{i}", **task_def} for i in range(7)]},
        {"name": "Test", "sandbox": None, "tasks": [{"name": f"t{i}", **task_def} for i in range(17)]},
        {"name": "Soundscrape", "sandbox": None, "tasks": [{"name": f"s{i}", **task_def} for i in range(10)]},
    ]

    def make_task(prefix, idx, state):
        return {
            "id": f"{prefix}-0000-4000-8000-{idx:012x}",
            "name": f"task_{idx}",
            "state": state,
            "started": 1_000,
            "ended": 2_000,
            "carried_from": None,
            "tests": None,
            "disabled": False,
        }

    hundreds_of_stages = [
        {"name": "Build", "tasks": [make_task("998a32d3", i, "pass") for i in range(7)]},
        {"name": "Test", "tasks": [make_task("998a32d3", 7 + i, "pass") for i in range(17)]},
        {"name": "Soundscrape", "tasks": [make_task("998a32d3", 24 + i, "fail" if i else "pass") for i in range(4)]},
    ]
    for i in range(360):
        state = "fail" if i % 15 == 0 else ("skipped" if i % 11 == 0 else "pass")
        hundreds_of_stages.append({"name": f"ss_{i}", "tasks": [make_task("998a32d3", 28 + i, state)]})

    normal_stages = [
        {"name": "Build", "tasks": [make_task("11111111", i, "pass") for i in range(7)]},
        {"name": "Test", "tasks": [make_task("11111111", 7 + i, "pass") for i in range(17)]},
        {"name": "Soundscrape", "tasks": [make_task("11111111", 24 + i, "pass") for i in range(10)]},
    ]
    run_id = "998a32d3-ae61-4519-bec2-3fcc9ce992c7"
    snapshot = {
        "name": "hundreds_of_stages",
        "pipelines": ["hundreds_of_stages"],
        "pipeline": {"Ok": {"stages": header_stages, "sandboxes": {}}},
        "runs": [
            {"id": "11111111-0000-4000-8000-000000000000", "pipeline": "hundreds_of_stages", "state": "pass",
             "commit": {"sha": "abc1234", "branch": "master"}, "stages": normal_stages},
            {"id": run_id, "pipeline": "hundreds_of_stages", "state": "fail",
             "commit": {"sha": "d08b503", "branch": "master"}, "stages": hundreds_of_stages},
        ],
    }
    saved = dict(shell.PIPELINES)
    shell.PIPELINES = {"hundreds_of_stages": shell.part("Pipeline", snapshot)}
    failures = []
    try:
        for width, height in ((1280, 800), (1440, 900), (390, 844)):
            page = browser.new_page(viewport={"width": width, "height": height})
            try:
                page.goto(f"{base}/pipeline/hundreds_of_stages")
                page.wait_for_selector(".grid .run a")
                page.wait_for_timeout(300)
                seen = page.evaluate("""(runId) => {
                    const overflow = document.documentElement.scrollWidth > document.documentElement.clientWidth + 1;
                    const row = [...document.querySelectorAll('.grid [role=row]:not(.head)')]
                        .find(r => r.querySelector('a[href*="' + runId + '"]'));
                    if (!row) return { overflow, missing: true };
                    const rowRect = row.getBoundingClientRect();
                    const runRect = row.querySelector('.run').getBoundingClientRect();
                    const available = rowRect.right - runRect.right;
                    const visible = [...row.querySelectorAll('.cell, .bar')].filter(el => el.checkVisibility());
                    let painted = 0;
                    let vanished = 0;
                    for (const el of visible) {
                        const r = el.getBoundingClientRect();
                        const cs = getComputedStyle(el);
                        const cw = r.width - parseFloat(cs.paddingLeft) - parseFloat(cs.paddingRight);
                        if (cw <= 0.5) vanished++;
                        else painted += cw;
                    }
                    const bars = [...row.querySelectorAll('a.bar')].filter(el => el.checkVisibility());
                    const bar = bars[0] ? {
                        href: bars[0].getAttribute('href'),
                        width: bars[0].getBoundingClientRect().width,
                        height: bars[0].getBoundingClientRect().height,
                        rects: bars[0].querySelectorAll('svg rect').length,
                        hasFail: bars[0].querySelectorAll('svg rect.fail').length > 0,
                        hasPass: bars[0].querySelectorAll('svg rect.pass').length > 0,
                        viewBox: bars[0].querySelector('svg') ? bars[0].querySelector('svg').getAttribute('viewBox') : '',
                    } : null;
                    const whole = row.querySelector('.whole > .cell');
                    const wholeBox = whole && whole.checkVisibility() ? whole.getBoundingClientRect() : null;
                    return { overflow, available, painted, vanished, barCount: bars.length, bar, wholeBox };
                }""", run_id)
                if seen.get("overflow"):
                    failures.append(f"{width}px: page scrolls sideways")
                if seen.get("missing"):
                    failures.append(f"{width}px: row missing")
                    continue
                if width > 640:
                    if seen["vanished"] > 0:
                        failures.append(f"{width}px: {seen['vanished']} visible cells vanished (0px content width)")
                    if seen["painted"] < seen["available"] - 12:
                        failures.append(
                            f"{width}px: painted width {seen['painted']:.1f}px leaves blank space in {seen['available']:.1f}px row"
                        )
                    if seen["barCount"] != 1 or not seen["bar"]:
                        failures.append(f"{width}px: expected 1 whole-run bar, got {seen['barCount']}")
                    else:
                        b = seen["bar"]
                        if f"?run={run_id}" not in (b["href"] or ""):
                            failures.append(f"{width}px: whole-run bar href {b['href']} does not link to run")
                        if abs(b["height"] - 24) > 0.5:
                            failures.append(f"{width}px: whole-run bar height {b['height']}px != 24px")
                        if not (b["hasPass"] and b["hasFail"]):
                            failures.append(f"{width}px: whole-run bar missing pass/fail tiles: {b}")
                else:
                    if not seen["wholeBox"] or seen["wholeBox"]["height"] < 44:
                        failures.append(f"{width}px: phone whole cell {seen['wholeBox']}")
            finally:
                page.close()
    finally:
        shell.PIPELINES = saved
    assert not failures, "\n".join(failures)


def a_pipeline_the_boss_lacks_says_so(browser, base):
    """A pipeline the boss lacks says so, under the tabs, without New Run: opened cold, with ?run=,
    and from another pipeline's grid (which used to stay up, the address naming another pipeline).
    It shows once a snapshot lists it, and says so again once one no longer does."""
    tabs = sorted(shell.listed(shell.PIPELINES.values()))
    context = browser.new_context(viewport={"width": 1280, "height": 800})
    context.add_init_script(STREAM)
    page = context.new_page()
    try:
        page.goto(f"{base}/pipeline/does-not-exist")
        page_shows(page, missing("does-not-exist", tabs), "opened cold")
        page.goto(f"{base}/pipeline/does-not-exist?run=6dfde3")
        page_shows(page, missing("does-not-exist", tabs), "with ?run=")

        page.locator(".tab", has_text="many_stages").click()
        page_shows(page, grid_of("many_stages", tabs), "its tab clicked")
        # A link in the app, as one in a log or a task's page would be.
        page.evaluate("""() => {
            const link = document.createElement('a');
            link.href = '/pipeline/gone';
            document.querySelector('.page:not([hidden]) main').append(link);
            link.click();
        }""")
        page_shows(page, missing("gone", tabs), "reached from many_stages")
        assert page.url.endswith("/pipeline/gone"), page.url

        # A fetch finds it: the stream opens again, every snapshot listing it.
        with_gone = sorted(tabs + ["gone"])
        gone = shell.part("Pipeline", {**body(), "name": "gone", "pipelines": with_gone})
        page.evaluate(SEND, gone.decode())
        page_shows(page, grid_of("gone", with_gone), "once a snapshot lists it")

        # And it goes again: a snapshot of another pipeline no longer lists it.
        page.evaluate(SEND, shell.part("Pipeline", {**body(), "pipelines": tabs}).decode())
        page_shows(page, missing("gone", tabs), "once a snapshot no longer lists it")
    finally:
        context.close()


def a_boss_with_no_pipelines_says_so(browser, base):
    """A boss with no pipelines sends no snapshot of one: the document, naming no first pipeline,
    says there is none, so a pipeline's URL says the boss lacks it, with no tabs."""
    saved, first = dict(shell.PIPELINES), shell.FIRST
    shell.PIPELINES.clear()
    shell.FIRST = None
    page = browser.new_page(viewport={"width": 1280, "height": 800})
    try:
        page.goto(f"{base}/pipeline/sqlite")
        page_shows(page, missing("sqlite", []), "with no pipelines")
        assert page.locator(".page:not([hidden]) nav.tabs").count() == 0
    finally:
        page.close()
        shell.PIPELINES.update(saved)
        shell.FIRST = first


# A run of soundslurp's, 508 tasks named at length, nearly all of them failed, and the run after it.
MANY_FAILED = 500
LONG_NAMES = [
    "ss_no_spotify_track_a_text_art_search_http_error_is_survived_and_keeps_embedded_art",
    "ss_offline_cli_apply_appends_extension_when_output_name_has_none",
    "ss_offline_cli_apply_round_trip_flac_tags_and_cover",
    "ss_offline_cli_dump_blank_mp3_null_fields_and_no_cover",
]


def many_failed():
    """soundslurp as run 807a00 had it: one stage of 508 tasks, the newest run failed all but 8 of
    them, the one before it passed."""
    task = {"worker": None, "labels": [], "image": None, "vm": None, "arch": None,
            "timeout": None, "sandbox": None, "needs": [], "secrets": []}
    names = [f"{LONG_NAMES[t % len(LONG_NAMES)]}_{t}" for t in range(508)]

    def one_run(r, failed):
        return {
            "id": f"807a0{r}00-3333-4000-8000-000000000000",
            "pipeline": "many_failed",
            "state": "fail" if failed else "pass",
            "commit": None,
            "stages": [{"name": "tasks", "tasks": [
                {"id": f"807a0{r}00-0000-4000-8000-{t:012x}", "name": name,
                 "state": "fail" if failed and t < MANY_FAILED else "pass",
                 "started": 1_000, "ended": 2_000} for t, name in enumerate(names)]}],
        }

    return {
        "name": "many_failed",
        "pipelines": ["many_failed"],
        "pipeline": {"Ok": {"stages": [{"name": "tasks", "sandbox": None,
                                        "tasks": [{"name": name, **task} for name in names]}],
                            "sandboxes": {}}},
        "runs": [one_run(2, True), one_run(1, False)],
    }


# Sideways scrolling of the page or of main, which scrolls down only. Task names in the header are
# clipped by their columns, so reaching past the screen's edge is no sideways scroll.
NO_SIDEWAYS = """() => {
    const problems = [];
    const page = document.scrollingElement;
    if (page.scrollWidth > page.clientWidth) {
        problems.push('the page is ' + page.scrollWidth + 'px wide in ' + page.clientWidth + 'px');
    }
    for (const main of document.querySelectorAll('main')) {
        if (main.scrollWidth > main.clientWidth) {
            problems.push('main is ' + main.scrollWidth + 'px wide in ' + main.clientWidth + 'px');
        }
    }
    const failed = document.querySelector('.grid .failed');
    if (failed && failed.getClientRects().length && failed.getBoundingClientRect().right > innerWidth + 0.5) {
        problems.push('what failed reaches ' + failed.getBoundingClientRect().right.toFixed(1) + 'px');
    }
    return problems;
}"""


def phone_colors():
    """soundslurp's runs as a phone showed them: one stage, and backend_x86 disabled and skipped
    in every run. 8fbaaf passed, f6b777 failed with its failure carried over from the run before,
    1da0fb was cancelled (a task cut short, the rest skipped), and one run is still running."""
    task = {"worker": None, "labels": [], "image": None, "vm": None, "arch": None,
            "timeout": None, "sandbox": None, "needs": [], "secrets": []}

    def t(r, n, name, state, started=1_000, carried=False, disabled=False):
        return {"id": f"c0100{r}00-0000-4000-8000-{n:012x}", "name": name, "state": state,
                "started": started, "ended": None if started is None else 2_000,
                "carried_from": f"c0100{r - 1}00-0000-4000-8000-{n:012x}" if carried else None,
                "disabled": disabled}

    def one_run(r, state, tasks, stages=1):
        per = [tasks[i::stages] for i in range(stages)]
        return {
            "id": f"c0100{r}00-3333-4000-8000-000000000000",
            "pipeline": "phone_colors",
            "state": state,
            "commit": None,
            "stages": [{"name": f"s{i}", "tasks": part} for i, part in enumerate(per)],
        }

    off = lambda r, carried=False: t(r, 0, "backend_x86", "skipped", None, carried, True)
    runs = [
        one_run(6, "running", [off(6), t(6, 1, "a", "pass"), t(6, 2, "b", "running", 1_000)]),
        one_run(5, "pass", [off(5, True), t(5, 1, "a", "pass"), t(5, 2, "b", "pass", carried=True)]),
        one_run(4, "fail", [off(4, True), t(4, 1, "a", "pass", carried=True),
                           t(4, 2, "b", "fail", carried=True)]),
        one_run(3, "fail", [off(3), t(3, 1, "a", "pass"), t(3, 2, "b", "skipped", 1_000),
                           t(3, 3, "c", "skipped", None)]),
        one_run(2, "fail", [off(2), t(2, 1, "a", "fail"), t(2, 2, "b", "pass")]),
        one_run(1, "pass", [off(1), t(1, 1, "a", "pass"), t(1, 2, "b", "pass")]),
    ]
    # The same six runs again, each spread over 12 stages, too many for a phone to show a stage
    # each: there a run is its one cell (.whole).
    many = []
    for run in runs:
        tasks = run["stages"][0]["tasks"]
        spread = one_run(int(run["id"][5]), run["state"], tasks, stages=12)
        spread["id"] = spread["id"].replace("c0100", "c0200")
        many.append(spread)
    stage = lambda i: {"name": f"s{i}", "sandbox": None, "tasks": []}
    return {
        "name": "phone_colors",
        "pipelines": ["phone_colors"],
        "pipeline": {"Ok": {"stages": [stage(0)], "sandboxes": {}}},
        "runs": many + runs,
    }


PHONE_CELLS = """() => [...document.querySelectorAll('.page:not([hidden]) .grid [role=row]:not(.head)')].map(row => {
    const cells = [...row.querySelectorAll('.cell, .whole a')].filter(c => {
        const box = c.getBoundingClientRect();
        return box.width > 0 && box.height > 0 && getComputedStyle(c).visibility !== 'hidden';
    });
    return {id: row.querySelector('.run').textContent.trim().slice(0, 6),
            cells: cells.map(c => [c.className, getComputedStyle(c).backgroundColor,
                                   getComputedStyle(c).opacity, Math.round(c.getBoundingClientRect().height)])};
})"""


def a_phone_colors_a_run_by_how_it_went(browser, base):
    """On a phone one cell stands for a stage, or for a run whose stages do not fit. It takes the
    color of the task most in need of a look: failed, then running, pending, cancelled, passed,
    and last a task skipped without running. soundslurp disables backend_x86, skipped in every
    run, and ranked before passed it painted every passing run gray (8fbaaf, 41083d). A carried
    over failure standing for its run faded the whole bar maroon (f6b777). At 320 and 390px, dark
    and light: a passing run is green, a failed one red, a cancelled one gray, a running one blue,
    all solid, whether a cell a stage or one cell a run."""
    failures = []
    want = {f"{prefix}{n}": state for prefix in ("c0100", "c0200")
            for n, state in ((6, "running"), (5, "pass"), (4, "fail"), (3, "skipped"),
                             (2, "fail"), (1, "pass"))}
    for width, height in ((320, 640), (390, 844)):
        for scheme in ("dark", "light"):
            context = browser.new_context(viewport={"width": width, "height": height},
                                          is_mobile=True, has_touch=True, color_scheme=scheme)
            page = context.new_page()
            try:
                settle(page, f"{base}/pipeline/phone_colors", ".grid .run a")
                # A running cell pulses its opacity; held still, only a carried-over fade shows.
                page.add_style_tag(content="* { animation: none !important; }")
                page.wait_for_timeout(300)
                for row in page.evaluate(PHONE_CELLS):
                    state = want.get(row["id"])
                    where = f"{width}px {scheme} run {row['id']}"
                    if state is None:
                        failures.append(f"{where}: unexpected run")
                    elif len(row["cells"]) != 1:
                        failures.append(f"{where}: {len(row['cells'])} cells show, not one")
                    else:
                        klass, color, opacity, tall = row["cells"][0]
                        if state not in klass.split():
                            failures.append(f"{where}: its cell is '{klass}', not {state}")
                        if color != css_rgb(FILLS[scheme][state]):
                            failures.append(f"{where}: its cell is {color}, not {state}'s")
                        if float(opacity) != 1:
                            failures.append(f"{where}: its cell is faded to {opacity}")
                        if tall < 32:
                            failures.append(f"{where}: its cell is {tall}px tall")
                    print(f"  {where}: {row['cells']}")
            finally:
                context.close()
    assert not failures, "\n".join(failures)


# Each run's row (its id, cells and, on a phone, what failed), top to bottom.
RUN_ROWS = """() => {
    const runs = [...document.querySelectorAll('.page:not([hidden]) .grid .run[role=rowheader]')];
    return runs.map(run => {
        const box = run.getBoundingClientRect();
        const failed = run.parentElement.querySelector('.failed');
        const shown = failed && getComputedStyle(failed).display !== 'none';
        const line = parseFloat(getComputedStyle(failed || run).lineHeight);
        return {
            id: run.textContent,
            top: box.top,
            bottom: Math.max(box.bottom, shown ? failed.getBoundingClientRect().bottom : box.bottom),
            failed: shown ? {
                height: failed.getBoundingClientRect().height,
                lines: Math.round(failed.getBoundingClientRect().height / line),
                clamped: failed.scrollHeight > failed.clientHeight + 1,
                names: failed.textContent.split(', ').length,
                right: failed.getBoundingClientRect().right,
            } : null,
        };
    });
}"""


def many_failed_tasks_stay_a_few_lines_on_a_phone(browser, base):
    """On a phone, what failed in a run is listed under its row, where no hover shows a cell's
    name. A run of 500 failed tasks with long names (soundslurp's 807a00) listed them all down the
    whole screen, pushing the next run far below it. The list stays three lines, ending in an
    ellipsis, and the next run follows right under it, at 320 and 390px, in dark and light, and
    nothing scrolls sideways. With a mouse at 1280px the list stays hidden."""
    failures = []
    cases = [(320, 640, True, "dark"), (320, 640, True, "light"),
             (390, 844, True, "dark"), (390, 844, True, "light"),
             (1280, 800, False, "dark")]
    for width, height, phone, scheme in cases:
        context = browser.new_context(
            viewport={"width": width, "height": height}, is_mobile=phone, has_touch=phone,
            color_scheme=scheme,
        )
        page = context.new_page()
        try:
            settle(page, f"{base}/pipeline/many_failed", ".grid .run a")
            where = f"{width}px {scheme}"
            rows = page.evaluate(RUN_ROWS)
            if len(rows) != 2:
                failures.append(f"{where}: {len(rows)} runs, not 2")
                continue
            failed, following = rows
            if phone:
                if not failed["failed"]:
                    failures.append(f"{where}: the failed run lists nothing that failed")
                else:
                    listed = failed["failed"]
                    if listed["names"] != MANY_FAILED:
                        failures.append(f"{where}: the list names {listed['names']} tasks, not {MANY_FAILED}")
                    if listed["lines"] > 3:
                        failures.append(f"{where}: what failed is {listed['lines']} lines tall ({listed['height']:.0f}px)")
                    if not listed["clamped"]:
                        failures.append(f"{where}: what failed is not cut off after its lines")
                    if listed["right"] > width + 0.5:
                        failures.append(f"{where}: what failed reaches {listed['right']:.0f}px")
                if following["top"] > height:
                    failures.append(f"{where}: the next run starts at {following['top']:.0f}px, below the screen")
            elif failed["failed"]:
                failures.append(f"{where}: with a mouse, what failed is listed under the row")
            gap = following["top"] - failed["bottom"]
            if gap > 44:
                failures.append(f"{where}: the next run is {gap:.0f}px under the failed run")
            failures += [f"{where}: {p}" for p in page.evaluate(NO_SIDEWAYS)]
        finally:
            context.close()
    assert not failures, "\n".join(failures)

def main():
    # The browser side runs in Playwright's image, which has no trunk.
    shell.require_fresh_dist()
    shell.PIPELINES["many_stages"] = shell.part("Pipeline", body())
    shell.PIPELINES["big_ish"] = shell.part("Pipeline", big_ish())
    shell.PIPELINES["many_failed"] = shell.part("Pipeline", many_failed())
    shell.PIPELINES["phone_colors"] = shell.part("Pipeline", phone_colors())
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
                run_rows_are_24px_tall,
                stages_pack_by_their_width,
                stages_sit_4px_apart,
                packed_stages_have_no_gaps,
                states_draw_in_their_colors,
                packed_stages_light_up_whole,
                the_popup_scrubs_through_a_stage,
                the_popup_spans_the_window_flush_against_the_stage,
                names_rise_as_tasks_close_in,
                popup_names_stay_in_their_own_task,
                the_popup_glides_then_holds_for_the_pointer,
                the_pointer_goes_from_anywhere_on_the_stage_into_the_popup,
                the_popup_is_links_edge_to_edge,
                popup_names_are_colored_by_state,
                hovering_opens_no_popup,
                a_right_click_opens_the_popup,
                the_wheel_scrolls_the_popup,
                a_packed_stage_opens_its_place_in_the_results,
                switching_pipelines_draws_at_once,
                a_run_opened_while_another_tab_loads_shows,
                a_run_draws_the_pipedef_it_ran,
                a_run_with_many_stages_does_not_vanish,
                a_pipeline_the_boss_lacks_says_so,
                a_boss_with_no_pipelines_says_so,
                live_changes_show_at_once_then_wait_a_second,
                loaded_tabs_switch_from_memory,
                a_tab_shown_before_keeps_its_grid,
                a_failure_among_a_thousand_tasks_shows,
                sqlite_s_grid_shows_as_quickly_as_a_small_one,
                tabs_never_flicker,
                many_failed_tasks_stay_a_few_lines_on_a_phone,
                a_phone_colors_a_run_by_how_it_went,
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
