"""A pipeline shaped like bettertest's own (five stages of 4 to 10 tasks, a long branch name, three
timing charts) in Chromium, at 320 and 390px with no touch screen, and at 1280:

- at a phone's width, whatever pointer the browser reports, in Chromium and WebKit, and with a
  desktop's scrollbar lane, each stage's cell stands in a column 44px or wider, takes a tap
  anywhere in the row's 44px and its column, and opens its task, or, where the five do not fit
  across (320px with a desktop's scrollbar lane), one cell a run takes it and opens the run's
  results; the run's id opens its results;
- tilted stage names rise from where their stage starts, half a line clear of each other across,
  none past the grid's edge or over the line above; pipeline_page.py's 41 stages show no names;
- a run's path in the header (its id: the tab names the pipeline) keeps to one line at 320 and
  390px, beside the commit, with no state label and no New Run, running or not, the header as tall
  at both; a passed task's path (pipeline, run, stage, task: the commit is a fact) keeps to one
  line at 390, two at 320, no crumb broken across lines; a running run's page offers Cancel Run,
  labelled, at the head of its results, in the same place at every width, and its task page in
  the header;
- no "/" between crumbs starts or ends a line on a task's page, at any width, and none comes before
  the first crumb, on a run's page or a task's, even unseen (the 12/19 QA's "/ 5e1f7e");
- every page has one main, to a screen reader and on screen: a run's results hide the grid behind
  them from both (the 12/19 QA found an empty second main);
- a stage's link (#) in a run's results stays on its name's line at 320 and 390px, a finger's
  size, and a pointer's at 1280 (the 12/19 QA found it on a line of its own at 320px);
- only a failure is a badge: a running run's "1 running" and its running task read like "passed";
- a run's totals each stay on one line, whole, and its page never scrolls sideways, at 320 and 390
  with the scrollbars a desktop browser draws (Playwright hides them by default) and on a phone;
- the grid's scrollbar keeps a lane of its own: the cells are as wide whether or not the grid
  scrolls, never under it, and the last row shows whole once scrolled to the end;
- hovering a bar of bettertest's own timing charts, drawn by its pipedef's code, names its time and
  limit, each once;
- no chart text is smaller than its axis labels, at 320, 390 and 1280px (the 12/13 QA found bar
  labels shrunk to 6px on a phone);
- a link to a run the page no longer holds says so, naming the run;
- a chart labels every bar at every width, in Chromium and WebKit, and no label comes within 4px of
  another (the 12/11 QA could not read the names of half the bars on a phone; the 12/20 QA found
  two touching at 1248px);
- a chart's labels stay inside its box at 320, 390 and 1280px, in Chromium and WebKit: upright,
  they never run out below it into what follows (the 12/18 QA reported the cold load chart's
  doing so at 320px);
- on a cold load whose font comes after plotly.js, the charts wait for it, then lay out as on a
  warm load, at 320 and 390px, in Chromium and WebKit (the 12/20 QA found the cold load chart's
  labels touching, drawn in the fallback font);
- each task's name in the results keeps to one line, from 320 to 1280px, 641 and 693 among them,
  in Chromium and WebKit (the 12/20 QA found "playwright_i / mage" at 693px);
- a task's state is a word of its own after its name in the path: "build_image pending", at every
  width, in Chromium and WebKit (the 12/20 QA read "build_imagepending");
- every task's row of the results lays out alike: its outcome and name on one line, how long it
  took below, under its stage's heading;
- views leave no gap: each row of them fills the width, a lone view included;
- a finished task's page (worker, time, three restart buttons, artifacts, notes and a log line
  longer than any phone) fits: nothing past the window's edge or cut off, nothing scrolls sideways;
- on a phone each stage is one cell, standing in its own column: the task most in need of a look
  (the 12/11 QA found task cells 7 to 9px wide); a failed one stands the row's full height and
  takes a tap 44px across, or its column's width where that is more (the 12/6 QA found a thin red
  sliver), and the run names the task that failed under its row (the 12/7 QA could not tell which
  it was); with a mouse at 1280, where the cell's tooltip names it, the row says nothing more;
- New Run sits beside the header's icons at 320 and 390px, with no mark beside them; the icons are
  labelled 44px squares in the same place on every page;
- New Run starts the page's part of the header at every width, at the left edge on a phone (the
  12/7 7pm QA found it left at 320px and right at 390);
- the workers table heads its columns with icons, each named (Worker, IP, Arch, Labels, Version,
  Busy, Memory, Disk, Running; uptime and the buttons have no icon, and there is no Host); a worker
  up shows the name it gives itself, one down its url, and both the IP the boss reaches them at;
  from 1250px every row keeps to one line, all as tall, its long text ending in an ellipsis rather
  than wrapping or widening the table, its short fields (IP, arch, version, busy, memory, an
  uptime of two units) whole, and at 1280px a running task whole; below 1250px, from 320 through
  693 and 1024, each worker is a block with nothing cut short; in Chromium and WebKit; Forget is a
  44px target in Chromium and WebKit;
- a log line longer than the window, unbroken, wraps inside the log at 320, 390 and 1280px, in
  Chromium and WebKit: nothing else scrolls sideways; a word that fits on a line never breaks
  across two at 320 and 390px;
- New Worker heads the workers page, in the same place at 320 and 390px, and the header there is
  the icons alone (the 12/7 QA found it squeezed under them at 320);
- a task page's restart buttons sit on one line under their label, each 44px tall on a phone;
- until the runs arrive the page says "Loading…", and nothing else: no empty grid, no skeleton;
- no page, at 320 or 390px, has anything past the window's edge or cut off within itself;
- each settings row keeps to one line at 320px;
- a running run's page and task page fit a phone with their Cancel Run;
- logged out below admin, the users page shows the boss's refusal, no form, and Log In under it,
  which goes to the login page and back there;
- where the grid has no room for task names, each cell still names its task and links its page;
- a run none of whose tasks said what its tests did shows no tests total;
- a cancelled task's time reads as its own at a phone's width: under its name, starting where its
  outcome does, nearer its own line than the next task's (the 12/16 QA took run 70e647's
  "took 27s" for a line between rows);
- a link to a task that does not exist says so, with the way back to the pipelines, and asks the
  boss once rather than retrying forever (the 12/15 and 12/16 QA found "Loading…" for good);
- a failed task's log opens at the first line naming a test it failed, at 320 and 1280px, in
  Chromium and WebKit, each failed test's first line marked across the log, and a running task's
  page goes there once its failures come, and stays as its last lines come; so does a log of
  2,000 blocks whose first failure is in a chunk that starts out of sight, which the browser does
  not lay out, and such a log follows its end as lines come, but not once scrolled up;
- a cancelled run's totals start with "run cancelled", a badge without a failure's red, at 320 and
  1280px; a run that failed for a task does not say it.
- a task a cancel cut short is cancelled on its page as in the results, and its grid cell opens it;
  one that never ran is skipped, and no link;
- Took, Tests and Failed start where their figures do;
- no page says anything in the console as it loads, in Chromium and WebKit.

The boss is shell.py's stand-in with this pipeline and its views. Like shell.py, it runs in
Playwright's image (see shell_nav.rs, which runs it in cargo test).
"""

import copy
import json
import runpy
import sys
from pathlib import Path

import pipeline_page
import shell

RUN = "5e1f7e57-0000-4000-8000-000000000001"
STAGES = [
    (
        "Prepare",
        ["build_image", "playwright_image", "made_on_worker", "made_in_container"],
    ),
    ("Build", ["packages", "arm_binary", "debian", "fedora", "arm"]),
    (
        "Install",
        [
            "debian",
            "fedora",
            "arm",
            "intern",
            "artifacts_arrive",
            "latest_artifact",
            "pinned_artifact",
            "artifact_mistakes",
        ],
    ),
    ("Reboot", ["debian", "fedora", "arm", "made_later"]),
    (
        "Check",
        [
            "debian_services",
            "debian_web_ui",
            "debian_tests_run",
            "fedora_services",
            "fedora_web_ui",
            "fedora_tests_run",
            "arm_rebooted",
            "cold_loads",
            "tab_switch",
            "navigation",
        ],
    ),
]
# Two running runs as the 12/3 QA met them: one just started, all pending, whose task page broke
# its path with a "/" left at a line's end; one under way, whose totals were squeezed.
STARTED = "23fef063-a115-4052-9e46-925914a09cc4"
UNDER_WAY = "75d7a9c1-8b42-401d-bc3c-4db2dcbd6cfa"
WAITING = "c2872d3b-6e5e-4bce-95c2-ad5370f2434f"
PHONES = [320, 390]
FINGER = 44
# The page on screen: the kept ones, hidden, carry a header and main of their own.
SHOWN = ".page:not([hidden])"


def body():
    spec = {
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
    stages = [
        {"name": stage, "sandbox": None, "tasks": [{"name": t, **spec} for t in tasks]}
        for stage, tasks in STAGES
    ]
    runs = []
    for number in range(3):
        ran = []
        for s, (stage, tasks) in enumerate(STAGES):
            ran.append(
                {
                    "name": stage,
                    "tasks": [
                        {
                            "id": f"5e1f7e57-{number:04x}-4000-8{s:03x}-{t:012x}",
                            "name": task,
                            "state": "pass",
                            "started": 1_000,
                            # From a fraction of a second to minutes: "took 9m 10s" is wider than "took 0.4s".
                            "ended": 1_000
                            + 400
                            + 137_000 * ((s * 7 + t * 3) % 5) * (t % 2),
                            "carried_from": None,
                            "tests": {"total": 10, "failed": 0}
                            if task.endswith("loads")
                            else None,
                        }
                        for t, task in enumerate(tasks)
                    ],
                }
            )
        runs.append(
            {
                "id": RUN[:-1] + str(number + 1),
                "pipeline": "selftest",
                "state": "pass",
                "commit": {
                    "sha": "546b9673f9e122c0bd843f3dbe6f7cb971f87080",
                    "branch": "race-1128-wip",
                },
                "stages": ran,
            }
        )
    failed = runs[2]
    failed["state"] = "fail"
    for s, stage in enumerate(failed["stages"]):
        for task in stage["tasks"]:
            if (s, task["name"]) == (2, "intern"):
                task["state"] = "fail"
            elif s > 2:
                task.update(state="skipped", worker=None, started=None, ended=None)
    runs[:0] = [running(STARTED, lambda s, t: "pending"), running(UNDER_WAY, under_way)]
    return {
        "name": "selftest",
        "pipelines": ["selftest", "app"],
        "pipeline": {"Ok": {"stages": stages, "sandboxes": {}}},
        "runs": runs,
    }


def under_way(s, t):
    """Prepare and three of Build passed, Build's fourth is running, the rest wait: 7 pass, 1
    running, 23 pending, as 75d7a9 stood."""
    if s == 0 or (s == 1 and t < 3):
        return "pass"
    return "running" if (s, t) == (1, 3) else "pending"


def task_run(task_id, name, state):
    return {
        "id": task_id,
        "name": name,
        "state": state,
        "started": None if state == "pending" else 1_000,
        "ended": 2_000 if state == "pass" else None,
        "carried_from": None,
        "tests": None,
    }


def running(run_id, state):
    stages = [
        {
            "name": stage,
            "tasks": [
                task_run(
                    WAITING
                    if (run_id, s, t) == (STARTED, 0, 0)
                    else f"{run_id[:8]}-0000-4000-8{s:03x}-{t:012x}",
                    task,
                    state(s, t),
                )
                for t, task in enumerate(tasks)
            ],
        }
        for s, (stage, tasks) in enumerate(STAGES)
    ]
    return {
        "id": run_id,
        "pipeline": "selftest",
        "state": "running",
        "commit": {
            "sha": "16f5794a2b3c4d5e6f708192a3b4c5d6e7f80912",
            "branch": "master",
        },
        "stages": stages,
    }


CANCELLED = "70e64799-13e8-417d-9591-22f6c86bd3cc"


def cancelled():
    """bettertest's own run 70e647 as the 12/16 QA met it: Prepare passed, then the run was
    cancelled 27s into Build.packages, which shows as cancelled with its time; the 26 tasks that
    never ran show as skipped, without one."""
    pipeline = body()
    run = pipeline["runs"][2]
    for s, stage in enumerate(run["stages"]):
        for task in stage["tasks"]:
            task.update(state="skipped", started=None, ended=None, tests=None)
            if s == 0:
                task.update(state="pass", started=1_000, ended=2_000)
            if (s, task["name"]) == (1, "packages"):
                task.update(started=1_000, ended=28_000)
    # A cancelled run is over, and did not pass.
    run.update(id=CANCELLED, state="fail")
    pipeline.update(name="cancelled", runs=[run])
    return pipeline


def waiting_task():
    """The started run's first task, waiting for a worker, as its page loads it."""
    run = running(STARTED, lambda s, t: "pending")
    return {
        "now": 10_000,
        "run": run,
        "carried_from": None,
        "log_deleted": None,
        "artifacts_deleted": None,
        "stage": "Prepare",
        "task": run["stages"][0]["tasks"][0],
        "lines": [
            {
                "stream": "bettertest",
                "line": "waiting: every worker with labels x86 is running as many tasks as it takes",
            }
        ],
        "artifacts": [],
        "failures": [],
    }


PAGES = ["pipeline", "task", "workers", "settings", "users"]
# What each speed check of .bettertest/bettertest.py logs: a timing for each of these, under its
# limit.
TIMINGS = {
    "cold_loads": [
        f"cold {how} {page}" for page in PAGES for how in ("first paint", "loaded")
    ],
    "tab_switch": ["tab switch"],
    "navigation": [
        f"{how} {page}" for page in PAGES[1:] for how in ("navigate to", "back from")
    ],
}
LIMIT = 400


def drawn_views():
    """The views of bettertest's own pipedef, drawn by its own code and the library's, as the boss
    draws them, from logs as frontend/test/speed.py prints them."""
    repo = Path(__file__).resolve().parents[2]
    sys.path.insert(0, str(repo / "pylib" / "src"))
    import bettertest

    def log(task):
        timings = enumerate(TIMINGS[task.__name__])
        return "".join(
            f"{what}: {100 + 7 * i} ms, limit {LIMIT} ms\n" for i, what in timings
        )

    # Before the pipedef imports it.
    bettertest.log = log
    pipedef = runpy.run_path(str(repo / ".bettertest" / "bettertest.py"))
    return json.loads(bettertest.views_json(pipedef))


VIEWS = drawn_views()


def settle(page, url, ready):
    page.goto(url)
    page.wait_for_selector(ready, state="attached")
    page.evaluate("document.fonts.ready")
    # The grid measures its names after rendering, then renders again; plotly draws a frame later.
    page.wait_for_timeout(500)


# Each row at a phone's width: for every cell shown (one a stage, its `most`, or one for the run,
# `whole`), its column, whether its own link takes the taps, and how many whole pixels down its
# middle and across its middle a tap lands on that link; and how wide the grid is.
ROW_TAPS = """() => [...document.querySelectorAll('.grid > :not(.head) > .run')].map(th => {
    const row = th.parentElement;
    const hit = (x, y) => document.elementFromPoint(x, y)?.closest('a');
    const cells = [...row.querySelectorAll('.cell')].filter(cell => cell.getClientRects().length);
    const taps = cells.filter(cell => cell.matches('a')).map(cell => {
        const link = cell;
        const box = cell.getBoundingClientRect();
        const [x, y] = [box.left + box.width / 2, box.top + box.height / 2];
        let down = 0, across = 0;
        for (let v = Math.floor(box.top) - 30; v < box.bottom + 30; v++) down += hit(x, v) === link;
        for (let h = Math.floor(box.left) - 30; h < box.right + 30; h++) across += hit(h, y) === link;
        return {column: box.width, own: down > 0, down, across, at: [x, y], href: link.getAttribute('href'),
                fail: cell.matches('.fail')};
    });
    const id = th.getBoundingClientRect();
    return {run: th.querySelector('a').textContent, href: th.querySelector('a').getAttribute('href'),
            shown: cells.length, whole: cells.filter(cell => cell.matches('.whole > *')).length, taps,
            id: [id.left + id.width / 2, id.top + 22], grid: document.querySelector('.grid').clientWidth};
})"""


def cells_take_a_finger_at_a_phones_width(engines, base):
    """The 12/8 QA found a phone's cells 8 to 12px wide, too narrow to aim a finger at, so a row
    took the taps and opened its run; the 12/11 QA found the cells links only 32px tall, and the
    12/12 QA cells 39px wide at 320px, and the 12/12 verification of the fix for that, 41 stages
    wrapping onto nine lines a run. Whatever the pointer, in Chromium and WebKit, every cell stands
    in a column 44px or wider, takes a tap anywhere in the row's 44px height and its column's
    width, and opens its task. Where the five stages do not fit across, a finger each past the
    run's id (320px with a desktop's scrollbar lane), each run is one cell instead, which opens its
    results; a phone, with no lane, fits them. The run's id opens its results."""
    failures = []
    for name, engine in engines:
        for width in PHONES:
            for touch in (False, True):
                context = engine.new_context(
                    viewport={"width": width, "height": 800},
                    has_touch=touch,
                    **({"is_mobile": touch} if name == "chromium" else {}),
                )
                page = context.new_page()
                where = f"{name} {width}px{' touch' if touch else ''}"
                settle(page, f"{base}/pipeline/selftest", ".grid a.cell")
                rows = page.evaluate(ROW_TAPS)
                if len(rows) != 5:
                    failures.append(f"{where}: {len(rows)} rows")
                fits = rows and rows[0]["grid"] >= 57 + 46 * len(STAGES)
                if touch and name != "chromium with scrollbars" and not fits:
                    failures.append(f"{where}: a phone's grid is {rows[0]['grid']}px wide")
                for row in rows:
                    shown = (row["shown"], row["whole"])
                    if shown != ((len(STAGES), 0) if fits else (1, 1)):
                        failures.append(
                            f"{where}: row {row['run']} shows {row['shown']} cells, {row['whole']} for the run"
                        )
                    if not fits and row["taps"][0]["href"] != row["href"]:
                        failures.append(
                            f"{where}: row {row['run']}'s cell opens {row['taps'][0]['href']}"
                        )
                    for tap in row["taps"]:
                        if tap["column"] < FINGER:
                            failures.append(
                                f"{where}: row {row['run']}: {tap['href']} is in a {tap['column']:.1f}px column"
                            )
                        if min(tap["down"], tap["across"]) < FINGER - 1:
                            failures.append(
                                f"{where}: row {row['run']}: {tap['href']} takes taps {tap['across']}x{tap['down']}px"
                            )

                def press(x, y):
                    if touch:
                        page.touchscreen.tap(x, y)
                    else:
                        page.mouse.click(x, y)

                grid = page.url
                taps = [tap for row in rows for tap in row["taps"]]
                for tap in (
                    next(tap for tap in taps if tap["fail"]),
                    next(tap for tap in taps if not tap["fail"]),
                ):
                    press(*tap["at"])
                    page.wait_for_url(lambda url: url != grid)
                    if page.url != base + tap["href"]:
                        failures.append(f"{where}: {tap['href']} opened {page.url}")
                    page.go_back()
                    page.wait_for_selector(".grid .run a")
                press(*rows[-1]["id"])
                page.wait_for_url(lambda url: url != grid)
                if "/pipeline/selftest?run=" not in page.url:
                    failures.append(f"{where}: a run's id opened {page.url}")
                elif not page.locator(".results a[href^='/task/']").count():
                    failures.append(f"{where}: the run's results link no task")
                context.close()
    assert not failures, "\n".join(failures)


# Each tilted stage name shown: how far its own left edge is from its stage's, before the rotation,
# how far apart it and the next one are across their slope, against its line, and how far it
# reaches past the grid's right edge and above its own line of names.
STAGE_NAMES = """() => [...document.querySelectorAll('.grid .stage')].filter(stage => stage.checkVisibility()).map((stage, i, all) => {
    const name = stage.querySelector('span');
    const angle = Math.asin(-new DOMMatrix(getComputedStyle(name).transform).b);
    const [box, shown] = [stage.getBoundingClientRect(), name.getBoundingClientRect()];
    const next = all[i + 1]?.getBoundingClientRect();
    const across = next && next.top === box.top ? (next.left - box.left) * Math.sin(angle) : null;
    return {name: name.textContent, offset: name.offsetLeft, angle: angle * 180 / Math.PI, across, line: name.offsetHeight,
            past: shown.right - document.querySelector('.grid').getBoundingClientRect().right, above: box.top - shown.top};
})"""


def stage_names_rise_from_their_stage(browser, base):
    """On a phone bettertest's own five stages' names tilt, none past the grid's edge or over the
    line above it. The 41 stages of pipeline_page.py's pipeline do not fit across, so their names
    give way, with the stages' cells, to one cell a run: the 12/12 verification of #94 found 1,330px
    of their names, tilted on nine lines, before the first run at 320px."""
    failures = []
    for width, path in [(w, p) for w in PHONES for p in ["selftest", "many_stages"]]:
        context = browser.new_context(
            viewport={"width": width, "height": 800}, is_mobile=True, has_touch=True
        )
        page = context.new_page()
        settle(page, f"{base}/pipeline/{path}", ".grid .run a")
        names = page.evaluate(STAGE_NAMES)
        if len(names) != {"selftest": len(STAGES), "many_stages": 0}[path]:
            failures.append(f"{width}px: {len(names)} of {path}'s names show")
        names = [n for n in names if n["angle"] > 0]
        if width == 320 and path == "selftest" and not names:
            failures.append("320px: selftest's names lie flat, so this checks nothing")
        for name in names:
            where = f"{width}px {name['name']}"
            if name["past"] > 0.5 or name["above"] > 0.5:
                failures.append(
                    f"{where}: {name['past']:.1f}px past the grid's edge, {name['above']:.1f}px over the line above"
                )
            if name["offset"] != 0:
                failures.append(
                    f"{where}: rises {name['offset']}px from where its stage starts"
                )
            # Upright, they are as far apart as their stages allow.
            if (
                name["across"] is not None
                and name["across"] < 1.5 * name["line"] - 0.5
                and name["angle"] < 89.9
            ):
                failures.append(
                    f"{where}: {name['across']:.1f}px from the next across, its line is {name['line']}px"
                )
        context.close()
    assert not failures, "\n".join(failures)


# The header's path and buttons: each child's line (by its middle) and where the context starts
# across.
HEADER = """() => {
    const context = document.querySelector('.page:not([hidden]) header .context');
    const left = context.getBoundingClientRect().left;
    const children = [...context.children].flatMap(c => c.classList.contains('actions') ? [...c.children] : [c]);
    return {
        height: document.querySelector('.page:not([hidden]) header').getBoundingClientRect().height,
        items: children.map(c => {
            const box = c.getBoundingClientRect();
            return {text: c.textContent, middle: box.top + box.height / 2, left: box.left - left};
        }),
    };
}"""


def lines(middles):
    found = []
    for middle in sorted(middles):
        if not found or middle - found[-1] > 12:
            found.append(middle)
    return found


# The header's path, without its facts and buttons: each crumb's text, by the middles of its lines.
PATH = """() => [...document.querySelector('.page:not([hidden]) header .context').children]
    .filter(crumb => !crumb.classList.contains('actions'))
    .map(crumb => {
        const text = document.createRange();
        text.selectNodeContents(crumb);
        const lines = [...text.getClientRects()].filter(r => r.width > 0);
        return {text: crumb.textContent, middles: lines.map(r => r.top + r.height / 2)};
    })"""


def paths_keep_to_a_line(browser, base):
    """The 12/7 QA found the run's path wrapping at 390px with New Run on a line of its own below
    it, and the task's breaking mid-path. How many lines each path may take, at each width."""
    pages = [
        (f"/pipeline/selftest?run={RUN}", ".results", {320: 1, 390: 1}),
        # Running: the 12/7 7pm QA found its commit and Cancel Run on a line of their own at 320px
        # but beside its id at 390.
        (f"/pipeline/selftest?run={STARTED}", ".results", {320: 1, 390: 1}),
        (f"/task/{FINISHED}", ".artifacts", {320: 2, 390: 1}),
        # A state that shows (not a pass) rides with the task's name, onto a second line if need be.
        (f"/task/{WAITING}", ".log", {320: 2, 390: 2}),
    ]
    says = {
        f"/pipeline/selftest?run={RUN}": ["5e1f7e", "race-1128-wip @ 546b967"],
        f"/pipeline/selftest?run={STARTED}": ["23fef0", "master @ 16f5794"],
    }
    tall = {}
    failures = []
    for width in PHONES:
        for touch in (False, True):
            context = browser.new_context(
                viewport={"width": width, "height": 800},
                is_mobile=touch,
                has_touch=touch,
            )
            page = context.new_page()
            for path, ready, most in pages:
                settle(page, f"{base}{path}", ready)
                where = f"{width}px{' touch' if touch else ''} {path}"
                crumbs = page.evaluate(PATH)
                taken = lines([m for crumb in crumbs for m in crumb["middles"]])
                if len(taken) > most[width]:
                    failures.append(
                        f"{where}: the path takes {len(taken)} lines: {crumbs}"
                    )
                for crumb in crumbs:
                    if len(lines(crumb["middles"])) != 1:
                        failures.append(f"{where}: {crumb['text']!r} breaks across lines")
                header = page.evaluate(HEADER)
                # The icons' row, the path's lines, the facts and buttons: 44px each, 10px apart,
                # over a 1px border.
                if path in says:
                    texts = [item["text"] for item in header["items"]]
                    if texts != says[path]:
                        failures.append(f"{where}: the header says {texts}")
                    if len(lines([item["middle"] for item in header["items"]])) != 1:
                        failures.append(f"{where}: the run's id and commit take more than a line")
                    if header["height"] > 10 + 2 * (FINGER + 10) + 1:
                        failures.append(f"{where}: the header is {header['height']}px tall")
                    tall.setdefault((path, touch), set()).add(header["height"])
            context.close()
    for (path, touch), heights in tall.items():
        if len(heights) != 1:
            failures.append(f"{path}{' touch' if touch else ''}: the header is {heights}px tall at {PHONES}")
    assert not failures, "\n".join(failures)


def running_runs_offer_cancel(browser, base):
    """A running run is cancelled with a labelled button: a phone shows no tooltip, which was all a
    red X had to say. On a task's page it is among the header's facts. On the run's own page it
    heads the results, in the same place at every width: in the header it fit beside the run's id
    and commit at 390px but not at 320 (the 12/7 7pm QA)."""
    failures = []
    places = {}
    for width in PHONES + [1280]:
        page = browser.new_page(viewport={"width": width, "height": 800})
        for path, ready, header, main in [
            (f"/pipeline/selftest?run={STARTED}", ".results", [], ["Cancel Run"]),
            (f"/task/{WAITING}", ".log", ["Cancel Run"], []),
        ]:
            settle(page, f"{base}{path}", ready)
            where = f"{width}px {path}"
            got = page.locator(f"{SHOWN} header button:not(.icon)").all_inner_texts()
            if got != header:
                failures.append(f"{where}: the header's buttons are {got}")
            got = page.locator(f"{SHOWN} main button").all_inner_texts()
            if got != main:
                failures.append(f"{where}: main's buttons are {got}")
            if main:
                places[width] = page.evaluate(MAIN_BUTTON)
            failures += [f"{where}: {m}" for m in page.evaluate(MISFITS)]
        page.close()
    # A phone's buttons are taller, for a finger: where one starts is its place.
    def where(place):
        return place and (place["text"], place["left"], place["top"], place["first"])

    for width, place in places.items():
        if where(place) != ("Cancel Run", 16, 16, True) or where(place) != where(places[PHONES[0]]):
            failures.append(f"{width}px: Cancel Run is at {place}, at {places[PHONES[0]]} at {PHONES[0]}px")
    assert not failures, "\n".join(failures)


# Every "/" the header's path shows: whether a crumb is beside it on its line, before and after.
# A separator is a crumb's ::before or ::after; one wholly outside the path's clipped box is not
# shown. Crumbs on one line overlap down the page.
SEPARATORS = """() => {
    const context = document.querySelector('.page:not([hidden]) header .context');
    const clips = getComputedStyle(context).overflowX !== 'visible';
    const edge = context.getBoundingClientRect();
    const items = [...context.children].map(e => ({e, box: e.getBoundingClientRect()}))
        .filter(({box}) => box.width > 0);
    const together = (a, b) => a.top < b.bottom - 1 && b.top < a.bottom - 1;
    const found = [];
    for (const {e, box} of items) {
        const own = getComputedStyle(e);
        for (const side of ['::before', '::after']) {
            const style = getComputedStyle(e, side);
            if (!style.content.includes('/')) continue;
            const width = parseFloat(style.width) || 1;
            const left = side === '::before'
                ? box.left + parseFloat(own.borderLeftWidth) + parseFloat(own.paddingLeft) + (parseFloat(style.marginLeft) || 0)
                : box.right - parseFloat(own.borderRightWidth) - parseFloat(own.paddingRight) - width;
            const right = left + width;
            if (clips && (right <= edge.left + 0.5 || left >= edge.right - 0.5)) continue;
            const others = items.filter(o => o.e !== e && together(o.box, box));
            found.push({
                crumb: e.textContent,
                side,
                before: side === '::after' || others.some(o => o.box.right <= left + 0.5),
                after: side === '::before' || others.some(o => o.box.left >= right - 0.5),
            });
        }
    }
    return found;
}"""


def separators_never_dangle(browser, base):
    failures = []
    # A run's own page has one crumb, its id: nothing to separate.
    pages = [f"/task/{WAITING}", f"/task/{FINISHED}"]
    for width in PHONES + [1280]:
        for touch in (False, True):
            context = browser.new_context(
                viewport={"width": width, "height": 800},
                is_mobile=touch,
                has_touch=touch,
            )
            page = context.new_page()
            for path in pages:
                settle(page, f"{base}{path}", "header .context")
                separators = page.evaluate(SEPARATORS)
                where = f"{width}px{' touch' if touch else ''} {path}"
                if not separators:
                    failures.append(f"{where}: no separators, so this checks nothing")
                for s in separators:
                    if not s["before"]:
                        failures.append(
                            f"{where}: the {s['side']} of {s['crumb']!r} starts a line"
                        )
                    if not s["after"]:
                        failures.append(
                            f"{where}: the {s['side']} of {s['crumb']!r} ends a line"
                        )
            context.close()
    assert not failures, "\n".join(failures)


# What comes before each crumb of the header's path.
BEFORE_CRUMBS = """() => [...document.querySelector('.page:not([hidden]) header .context').children]
    .filter(crumb => !crumb.classList.contains('actions'))
    .map(crumb => getComputedStyle(crumb, '::before').content)"""
CRUMB_SEPARATOR = '"/"'


def paths_start_with_their_first_crumb(engines, base):
    """The 12/19 QA found "/" before the run's id in its header: every crumb had a "/" before it,
    and clipping hid the first one's from the eye but not from a screen reader, which read "/
    5e1f7e". A run's path and a task's start with their first crumb, with a "/" between each two."""
    pages = [(f"/pipeline/selftest?run={RUN}", ".results", 1), (f"/task/{FINISHED}", ".artifacts", 4)]
    failures = []
    for name, engine in engines:
        for width in PHONES + [1280]:
            page = engine.new_page(viewport={"width": width, "height": 800})
            for path, ready, crumbs in pages:
                settle(page, f"{base}{path}", ready)
                where = f"{name} {width}px {path}"
                first = page.locator(f"{SHOWN} header .context").aria_snapshot().splitlines()[0]
                if not first.startswith('- link "') or first.startswith('- link "/'):
                    failures.append(f"{where}: the path reads {first!r} first")
                separators = [CRUMB_SEPARATOR] * (crumbs - 1)
                if page.evaluate(BEFORE_CRUMBS) != ["none"] + separators:
                    failures.append(f"{where}: before its crumbs, {page.evaluate(BEFORE_CRUMBS)}")
            page.close()
    assert not failures, "\n".join(failures)


def one_main_a_page(engines, base):
    """The 12/19 QA found two mains on a run's page, the first empty: the grid's, kept laid out
    behind the results so going back finds it as it was left, was a landmark still. Every page, and
    a run's however it was reached, has one main a screen reader finds, and one shown."""
    pages = [
        ("/pipeline/selftest", ".grid a.cell"),
        (f"/pipeline/selftest?run={RUN}", ".results"),
        (f"/task/{FINISHED}", ".artifacts"),
        ("/workers", "table.workers .worker"),
        ("/settings", "form.settings"),
        ("/users", "form.add"),
        ("/secrets", "form.add"),
        ("/login", "form.login"),
    ]
    failures = []

    def check(page, where):
        landmarks = [
            line for line in page.locator("body").aria_snapshot().splitlines()
            if line.strip() == "- main" or line.strip().startswith("- main:")
        ]
        shown = page.locator(f"{SHOWN} main:not([hidden])").count()
        if len(landmarks) != 1 or shown != 1:
            failures.append(f"{where}: {len(landmarks)} main landmarks, {shown} mains shown")

    for name, engine in engines:
        page = engine.new_page(viewport={"width": 390, "height": 800})
        for path, ready in pages:
            settle(page, f"{base}{path}", ready)
            check(page, f"{name} {path}")
        # In the app: another pipeline's grid, then back, then a run's results over the grid.
        settle(page, f"{base}/pipeline/selftest", ".grid a.cell")
        page.click(f"{SHOWN} nav.tabs a[href='/pipeline/app']")
        page.wait_for_selector(f"{SHOWN} main:not([hidden]) .grid a.cell")
        check(page, f"{name} app's grid after selftest's")
        page.click(f"{SHOWN} nav.tabs a[href='/pipeline/selftest']")
        page.click(f"{SHOWN} main:not([hidden]) .grid .run a[href$='{RUN}']")
        page.wait_for_selector(f"{SHOWN} .results")
        check(page, f"{name} a run's results from the grid")
        page.close()
    assert not failures, "\n".join(failures)


# Each stage heading of a run's results: whether its link (#) sits on its name's line, after it,
# how big it is, and whether a tap at its middle lands on it; then how far main scrolls sideways.
STAGE_LINKS = """() => {
    const main = document.querySelector('.page:not([hidden]) main:not([hidden])');
    const links = [...main.querySelectorAll('.part summary')].map(summary => {
        summary.scrollIntoView({block: 'center'});
        const name = summary.querySelector('h2').getBoundingClientRect();
        const link = summary.querySelector('.anchor');
        const box = link.getBoundingClientRect();
        const middle = name.top + name.height / 2;
        return {
            stage: summary.querySelector('h2').textContent, width: box.width, height: box.height,
            beside: box.top < middle && middle < box.bottom && box.left >= name.right,
            hit: document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2)?.closest('a') === link,
        };
    });
    return {links, sideways: main.scrollWidth - main.clientWidth};
}"""


def stage_links_stay_by_their_names(engines, base):
    """The 12/19 QA found a stage's link (#) on a line of its own at 320px, below the tally. It
    follows the stage's name on its line, a failure's badge or not, at 320 and 390px, by touch or
    not, with a desktop's scrollbars too, taking a finger (44px square) there and a pointer (24px)
    at 1280, and nothing scrolls sideways."""
    runs = [RUN, f"{RUN[:-1]}3"]
    failures = []
    for name, engine in engines:
        for width in PHONES + [1280]:
            for touch in (False, True) if width in PHONES else (False,):
                context = engine.new_context(
                    viewport={"width": width, "height": 800}, is_mobile=touch, has_touch=touch
                )
                page = context.new_page()
                least = FINGER if width in PHONES else 24
                for run in runs:
                    settle(page, f"{base}/pipeline/selftest?run={run}", ".results")
                    where = f"{name} {width}px{' touch' if touch else ''} {run[:6]}"
                    got = page.evaluate(STAGE_LINKS)
                    if len(got["links"]) != len(STAGES):
                        failures.append(f"{where}: {len(got['links'])} stage headings")
                    for link in got["links"]:
                        if not link["beside"] or not link["hit"]:
                            failures.append(f"{where}: {link['stage']}'s # {link}")
                        if min(link["width"], link["height"]) < least:
                            failures.append(f"{where}: {link['stage']}'s # is {link['width']}x{link['height']}px")
                    if got["sideways"] > 0:
                        failures.append(f"{where}: main scrolls {got['sideways']}px sideways")
                    failures += [f"{where}: {m}" for m in page.evaluate(MISFITS)]
                context.close()
    assert not failures, "\n".join(failures)


# A run's totals: each one's lines and whether it is cut off, and how wide main scrolls.
TOTALS = """() => {
    const main = document.querySelector('.page:not([hidden]) main:not([hidden])');
    const edge = main.getBoundingClientRect().left + main.clientWidth - parseFloat(getComputedStyle(main).paddingRight);
    return {
        scroll: main.scrollWidth, room: main.clientWidth,
        totals: [...document.querySelectorAll('.totals > *')].map(t => {
            // The lines its words are on: a link a finger can take stands taller than they do.
            const words = document.createTreeWalker(t, NodeFilter.SHOW_TEXT);
            const tops = [];
            while (words.nextNode()) {
                const text = document.createRange();
                text.selectNodeContents(words.currentNode);
                tops.push(...[...text.getClientRects()].map(r => Math.round(r.bottom)));
            }
            const lines = new Set(tops);
            return {text: t.textContent, lines: lines.size, cut: t.scrollWidth > t.clientWidth,
                    past: t.getBoundingClientRect().right - edge};
        }),
    };
}"""


def totals_stay_whole(scrollbars, base):
    failures = []
    for width in PHONES + [1280]:
        for touch in (False, True):
            context = scrollbars.new_context(
                viewport={"width": width, "height": 800},
                is_mobile=touch,
                has_touch=touch,
            )
            page = context.new_page()
            settle(page, f"{base}/pipeline/selftest?run={UNDER_WAY}", ".results")
            found = page.evaluate(TOTALS)
            where = f"{width}px{' touch' if touch else ''}"
            texts = [t["text"] for t in found["totals"]]
            # None of its tasks has said what its tests did, so no "0 of 0 tests failed" (the 12/8
            # QA found it on a run of tasks that run no tests); running, it took no time yet. Then
            # the run before it, to compare with.
            before = ["Previous run 5e1f7e", "31 of 31 tasks passed", "0 of 10 tests failed", "took 9m 08s"]
            if texts != ["7 of 31 tasks passed", "1 running", "23 pending", *before]:
                failures.append(
                    f"{where}: totals {texts}, so this checks the wrong run"
                )
            if found["scroll"] > found["room"]:
                failures.append(
                    f"{where}: main scrolls sideways, {found['scroll']}px in {found['room']}px"
                )
            for t in found["totals"]:
                if t["lines"] != 1:
                    failures.append(f"{where}: {t['text']!r} takes {t['lines']} lines")
                if t["cut"] or t["past"] > 0.5:
                    failures.append(
                        f"{where}: {t['text']!r} is cut off, {t['past']:.0f}px past the edge"
                    )
            context.close()
    assert not failures, "\n".join(failures)


# How each state on the results page is drawn: its text, color and background.
STATES = """() => [...document.querySelectorAll('.results .state, .totals .state')].map(e => {
    const style = getComputedStyle(e);
    return [e.textContent, style.color, style.backgroundColor];
})"""


def only_failures_are_badges(browser, base):
    """The 12/12 QA found a run's "1 running" and its tasks' "running" orange badges among plain
    "pending" and "passed": a task running is no more than one waiting or done. Whatever is still
    running reads like those, its text's color on no ground of its own, as its moving cell on the
    grid shows it under way; only a failure is a badge."""
    page = browser.new_page(viewport={"width": 390, "height": 800})
    settle(page, f"{base}/pipeline/selftest?run={UNDER_WAY}", ".results")
    states = page.evaluate(STATES)
    # The run that failed, for the badges.
    settle(page, f"{base}/pipeline/selftest?run={RUN[:-1]}3", ".results")
    states += page.evaluate(STATES)
    page.close()
    plain = {text: (color, ground) for text, color, ground in states if text == "passed"}
    badges = [s for s in states if s[2] != "rgba(0, 0, 0, 0)"]
    running = [s for s in states if "running" in s[0]]
    failures = []
    if len(running) != 2 or not plain:
        failures.append(f"no running or passed states, so this checks nothing: {states}")
    for text, color, ground in running:
        if (color, ground) != plain.get("passed"):
            failures.append(f"{text!r} is {color} on {ground}, passed {plain.get('passed')}")
    if not badges or any(not s[0].endswith(("failed", "errored")) for s in badges):
        failures.append(f"the badges are {badges}")
    assert not failures, "\n".join(failures)


# The grid against its pane: how wide it is, how far its cells stay from the pane's edge and its
# scrollbar, and where the last row ends once scrolled to the end.
GRID_PANE = """() => {
    const main = document.querySelector('.page:not([hidden]) main:not([hidden])');
    const pane = main.getBoundingClientRect();
    const cells = [...main.querySelectorAll('.grid .cell')].map(c => c.getBoundingClientRect());
    const right = Math.max(...cells.map(c => c.right));
    const scrolls = main.scrollHeight > main.clientHeight;
    main.scrollTop = main.scrollHeight;
    const rows = [...main.querySelectorAll('.grid > :not(.head) > .run')];
    return {
        width: main.querySelector('.grid').getBoundingClientRect().width,
        scrolls,
        bar: pane.left + main.clientWidth - right,
        edge: pane.right - right,
        lastRow: rows[rows.length - 1].getBoundingClientRect().bottom - (pane.top + main.clientHeight),
    };
}"""


def grid_scrollbar_keeps_its_own_lane(scrollbars, base):
    failures = []
    for width in PHONES + [1280]:
        for touch in (False, True):
            widths = {}
            for height in (2000, 300):
                context = scrollbars.new_context(
                    viewport={"width": width, "height": height},
                    is_mobile=touch,
                    has_touch=touch,
                )
                page = context.new_page()
                settle(page, f"{base}/pipeline/selftest", ".grid a.cell")
                pane = page.evaluate(GRID_PANE)
                where = f"{width}x{height}{' touch' if touch else ''}"
                if pane["scrolls"] != (height == 300):
                    failures.append(
                        f"{where}: the grid {'scrolls' if pane['scrolls'] else 'does not scroll'}, so this checks nothing"
                    )
                widths[height] = pane["width"]
                # Clear of a desktop scrollbar's lane, and of a phone's, which floats over the pane.
                if pane["bar"] < 0 or pane["edge"] < 8:
                    failures.append(
                        f"{where}: the cells reach {pane['bar']:.0f}px from the scrollbar, {pane['edge']:.0f}px from the edge"
                    )
                if pane["lastRow"] > 0.5:
                    failures.append(
                        f"{where}: scrolled to the end, the last row is cut off by {pane['lastRow']:.0f}px"
                    )
                context.close()
            if abs(widths[2000] - widths[300]) > 0.5:
                failures.append(
                    f"{width}px{' touch' if touch else ''}: the grid is {widths[2000]:.0f}px wide, {widths[300]:.0f}px once it scrolls"
                )
    assert not failures, "\n".join(failures)


# Each chart's box, and its x axis's category labels' boxes, left to right.
CHART_LABELS = """() => [...document.querySelectorAll('.view')].map(view => ({
    name: view.querySelector('figcaption').textContent,
    chart: view.querySelector('.figure').getBoundingClientRect().toJSON(),
    boxes: [...view.querySelectorAll('.xtick text')].map(t => t.getBoundingClientRect())
        .map(({left, right, top, bottom}) => ({left, right, top, bottom}))
        .sort((a, b) => a.left - b.left),
}))"""


def charts_name_every_bar(engines, base):
    """Every bar is labelled, and side by side no two labels come within 4px of each other: the
    12/20 QA found "cold first paint pipeline" running into "cold loaded pipeline" at 1248px, flat
    labels plotly drew 2.9px apart."""
    failures = []
    for name, engine in engines:
        for width in PHONES + [693, 1248, 1280]:
            page = engine.new_page(viewport={"width": width, "height": 800})
            settle(page, f"{base}/pipeline/selftest?run={RUN}", ".view .xtick")
            for chart, view in zip(page.evaluate(CHART_LABELS), VIEWS):
                where = f"{name} {width}px {chart['name']}"
                boxes = chart["boxes"]
                categories = len(view["figure"]["data"][0]["x"])
                if not boxes:
                    failures.append(f"{where}: no labels")
                # Slanted, a long label's box reaches over its neighbour's, so only side by side
                # counts: boxes that share some height.
                for a, b in zip(boxes, boxes[1:]):
                    if b["left"] - a["right"] < 4 and a["bottom"] > b["top"]:
                        failures.append(f"{where}: labels {b['left'] - a['right']:.1f}px apart: {a}, {b}")
                if len(boxes) != categories:
                    failures.append(f"{where}: {len(boxes)} labels for {categories} bars")
            page.close()
    assert not failures, "\n".join(failures)


def chart_labels_stay_in_their_chart(engines, base):
    failures = []
    for name, engine in engines:
        for width in PHONES + [1280]:
            page = engine.new_page(viewport={"width": width, "height": 800})
            settle(page, f"{base}/pipeline/selftest?run={RUN}", ".view .xtick")
            for chart in page.evaluate(CHART_LABELS):
                box = chart["chart"]
                for label in chart["boxes"]:
                    inside = (
                        label["bottom"] <= box["bottom"] + 0.5
                        and label["left"] >= box["left"] - 0.5
                        and label["right"] <= box["right"] + 0.5
                    )
                    if not inside:
                        failures.append(
                            f"{name} {width}px {chart['name']}: a label at {label} runs out of the chart at {box}"
                        )
            page.close()
    assert not failures, "\n".join(failures)


def charts_wait_for_their_font(engines, base):
    """Plotly measures a chart's labels once, as it draws them. On a cold load whose Archivo comes
    after plotly.js, the 12/20 QA found the cold load chart's labels touching at 320 and 390px:
    drawn in the fallback font, 2.6px apart. Held back that way, the font keeps the charts
    undrawn, and once it comes they lay out as on a warm load, at 320 and 390px, in Chromium and
    WebKit."""
    failures = []
    url = f"{base}/pipeline/selftest?run={RUN}"
    for name, engine in engines:
        for width in PHONES:
            where = f"{name} {width}px"
            warm = engine.new_page(viewport={"width": width, "height": 800})
            settle(warm, url, ".view .xtick")
            expected = warm.evaluate(CHART_LABELS)
            warm.close()
            context = engine.new_context(viewport={"width": width, "height": 800})
            held = []
            context.route("**/archivo.*.woff2", lambda route: held.append(route))
            page = context.new_page()
            page.goto(url, wait_until="commit")
            page.wait_for_function("window.Plotly && document.querySelector('.view .figure')")
            page.wait_for_timeout(500)
            if not held:
                failures.append(f"{where}: Archivo was never asked for")
            if page.locator(".view .xtick").count():
                failures.append(f"{where}: the charts were drawn before Archivo came")
            for route in held:
                route.continue_()
            page.wait_for_selector(".view .xtick", state="attached")
            page.evaluate("document.fonts.ready")
            page.wait_for_timeout(500)
            for chart, warm_chart in zip(page.evaluate(CHART_LABELS), expected):
                if chart != warm_chart:
                    failures.append(
                        f"{where} {chart['name']}: drawn {chart}, on a warm load {warm_chart}"
                    )
            context.close()
    assert not failures, "\n".join(failures)


def charts_say_each_time_once(browser, base):
    """Hovering a bar of the pipedef's own timing charts names its time and its limit, each once:
    the review of #89 found "100 ms ms", the y axis's suffix and the hover text's both."""
    page = browser.new_page(viewport={"width": 1280, "height": 800})
    settle(page, f"{base}/pipeline/selftest?run={RUN}", ".view .xtick")
    bar = page.locator(".view .barlayer .point path").first
    box = bar.bounding_box()
    page.mouse.move(box["x"] + box["width"] / 2, box["y"] + box["height"] / 2)
    hover = page.locator(".view .hoverlayer .hovertext")
    hover.wait_for()
    text = hover.text_content()
    page.close()
    assert text == f"cold first paint pipeline: 100 ms, limit {LIMIT} ms", f"its hover reads {text!r}"


# Each chart's text drawn on screen: what it says and its font size as drawn (plotly shrinks text
# with a scale, not the font size; upright or flat alike), its x axis's labels apart.
CHART_TEXT = """() => [...document.querySelectorAll('.view')].map(view => {
    const drawn = [...view.querySelectorAll('svg text')].filter(t => t.textContent && t.checkVisibility())
        .map(t => {
            const m = t.getScreenCTM();
            const size = parseFloat(getComputedStyle(t).fontSize) * Math.sqrt(Math.abs(m.a * m.d - m.b * m.c));
            return {text: t.textContent, size, tick: !!t.closest('.xtick')};
        });
    return {name: view.querySelector('figcaption').textContent, drawn};
})"""


def chart_text_reads_on_a_phone(browser, base):
    """Plotly shrinks text to fit where it goes: the 12/13 QA found a phone's bar labels drawn at 6px,
    under axis labels of 14. No chart's text is drawn smaller than its x axis's labels."""
    failures = []
    for width in PHONES + [1280]:
        page = browser.new_page(viewport={"width": width, "height": 800})
        settle(page, f"{base}/pipeline/selftest?run={RUN}", ".view .xtick")
        for chart in page.evaluate(CHART_TEXT):
            ticks = [t["size"] for t in chart["drawn"] if t["tick"]]
            if not ticks:
                failures.append(f"{width}px {chart['name']}: no x axis labels")
                continue
            for small in [t for t in chart["drawn"] if t["size"] < min(ticks) - 0.5]:
                failures.append(
                    f"{width}px {chart['name']}: {small['text']!r} is drawn at {small['size']:.1f}px,"
                    f" its axis labels at {min(ticks):.1f}px"
                )
        page.close()
    assert not failures, "\n".join(failures)


def unknown_runs_say_why(browser, base):
    """A link to a run the page's snapshot no longer holds names the run, not the pipeline."""
    page = browser.new_page(viewport={"width": 1280, "height": 800})
    gone = "6dfde700-0000-4000-8000-000000000000"
    settle(page, f"{base}/pipeline/selftest?run={gone}", "pre.notice")
    text = page.locator(f"{SHOWN} main pre.notice").text_content()
    page.close()
    assert text == f"run {gone} is not one of the 50 newest", text


# Each results row: where its name and how long it took are, against the row.
ROWS = """() => [...document.querySelectorAll('.results tbody tr')].map(row => {
    const at = e => e.getBoundingClientRect();
    const name = at(row.querySelector('a'));
    const took = at(row.querySelector('td[data-label="took"]'));
    return {text: row.innerText.replace(/\\s+/g, ' '), nameBottom: name.bottom, tookTop: took.top,
            tookLeft: took.left - at(row).left, nameLeft: name.left - at(row).left};
})"""


def task_rows_lay_out_alike(browser, base):
    failures = []
    for width in PHONES:
        page = browser.new_page(viewport={"width": width, "height": 800})
        settle(page, f"{base}/pipeline/selftest?run={RUN}", ".results")
        rows = page.evaluate(ROWS)
        tasks = sum(len(tasks) for _, tasks in STAGES)
        if len(rows) != tasks:
            failures.append(f"{width}px: {len(rows)} rows for {tasks} tasks")
        for row in rows:
            if row["tookTop"] < row["nameBottom"] - 1 or abs(row["tookLeft"]) > 1:
                failures.append(
                    f"{width}px: {row['text']!r} has its time beside its name, not below"
                )
            # Its outcome needs no label, so it stands closer than a worker's fields: with the gap a
            # worker's take, made_in_container fell to a line of its own at 320px.
            if row["nameLeft"] < 1:
                failures.append(f"{width}px: {row['text']!r} has its name on a line of its own")
        page.close()
    assert not failures, "\n".join(failures)


# Each task's name in the results, and how many lines it takes; and how wide the page is.
NAMES = """() => ({
    names: [...document.querySelectorAll('.results tbody td a')].map(a => {
        const range = document.createRange();
        range.selectNodeContents(a);
        const rects = [...range.getClientRects()].filter(r => r.width && r.height);
        return {text: a.textContent, lines: new Set(rects.map(r => Math.round(r.top + r.height / 2))).size};
    }),
    width: document.documentElement.scrollWidth,
})"""


def task_names_stay_whole(engines, base):
    """The 12/20 QA found the results breaking names mid-word at 693px ("playwright_i / mage",
    "made_on_w / orker"): the Took, Tests and Failed columns were 120px each, leaving a name 86px.
    At every width, from a phone's to a desktop's, each name of bettertest's own pipeline keeps to
    one line, and nothing scrolls sideways."""
    failures = []
    for name, engine in engines:
        for width in PHONES + [641, 693, 800, 1024, 1280]:
            page = engine.new_page(viewport={"width": width, "height": 800})
            settle(page, f"{base}/pipeline/selftest?run={RUN}", ".results")
            got = page.evaluate(NAMES)
            where = f"{name} {width}px"
            if len(got["names"]) != sum(len(tasks) for _, tasks in STAGES):
                failures.append(f"{where}: {len(got['names'])} names")
            for task in got["names"]:
                if task["lines"] != 1:
                    failures.append(f"{where}: {task['text']} takes {task['lines']} lines")
            if got["width"] > width:
                failures.append(f"{where}: the page is {got['width']}px wide")
            page.close()
    assert not failures, "\n".join(failures)


# A task page's last crumb, as it reads (its text) and as it shows: where its name ends and its
# state starts.
LAST_CRUMB = """() => {
    const state = document.querySelector('.page:not([hidden]) header .context .state');
    const range = document.createRange();
    range.selectNodeContents(state.parentElement.firstChild);
    return {text: state.parentElement.innerText, name: range.getBoundingClientRect().right,
            state: state.getBoundingClientRect().left};
}"""


def a_tasks_state_is_a_word_of_its_own(engines, base):
    """The 12/20 QA read "build_imagepending" on a waiting task's page, at every width: the state
    stood apart from the name by a margin, which copies, and reads aloud, as nothing."""
    failures = []
    for name, engine in engines:
        for width in PHONES + [693, 1280]:
            page = engine.new_page(viewport={"width": width, "height": 800})
            settle(page, f"{base}/task/{WAITING}", "header .context .state")
            got = page.evaluate(LAST_CRUMB)
            where = f"{name} {width}px"
            if got["text"] != "build_image pending":
                failures.append(f"{where}: the task's crumb reads {got['text']!r}")
            # A space and then some: 2.8px alone in WebKit, a gap the eye skips.
            if got["state"] - got["name"] < 8:
                failures.append(f"{where}: its state starts {got['state'] - got['name']}px after its name")
            page.close()
    assert not failures, "\n".join(failures)


# Each results row's outcome's words and its time, and the outcome of the row after it.
TIMES = """() => [...document.querySelectorAll('.results tbody tr')].map(row => {
    const words = e => {
        const range = document.createRange();
        range.selectNodeContents(e);
        return range.getBoundingClientRect();
    };
    const next = row.nextElementSibling?.querySelector('.state');
    const took = row.querySelector('td[data-label="took"]');
    return {text: row.innerText.replace(/\\s+/g, ' '), outcome: words(row.querySelector('.state')),
            took: took.textContent ? took.getBoundingClientRect() : null, next: next && words(next)};
})"""


def a_tasks_time_reads_as_its_own(browser, base):
    failures = []
    for width in PHONES:
        page = browser.new_page(viewport={"width": width, "height": 800})
        settle(page, f"{base}/pipeline/cancelled?run={CANCELLED}", ".results")
        rows = [row for row in page.evaluate(TIMES) if row["took"] and row["next"]]
        # The one the cancel cut short; the tasks it skipped never ran, and took no time.
        timed = [row["text"] for row in rows if row["text"].startswith(("cancelled", "skipped"))]
        if timed != ["cancelled packages 27s"]:
            failures.append(f"{width}px: the cancelled and skipped tasks with a time are {timed}")
        for row in rows:
            outcome, took, next = row["outcome"], row["took"], row["next"]
            if abs(took["left"] - outcome["left"]) > 1:
                failures.append(
                    f"{width}px: {row['text']!r}: its time starts at {took['left']}px, its outcome at {outcome['left']}px"
                )
            above, below = took["top"] - outcome["bottom"], next["top"] - took["bottom"]
            if above > below / 2:
                failures.append(
                    f"{width}px: {row['text']!r}: its time is {above}px under its line, {below}px over the next"
                )
        page.close()
    assert not failures, "\n".join(failures)


def missing_tasks_say_so(browser, base):
    """The boss has no task 0000…: the page says so, in the person's words, and offers the way
    back, which goes to the pipeline; and it asks the boss once, not every 2s."""
    failures = []
    gone = "00000000-0000-0000-0000-000000000000"
    for width in [320, 1280]:
        page = browser.new_page(viewport={"width": width, "height": 800})
        asked = []
        page.on("request", lambda r: gone in r.url and asked.append(r.method))
        settle(page, f"{base}/task/{gone}", f"{SHOWN} pre.notice")
        notice = page.inner_text(f"{SHOWN} pre.notice")
        if notice != "There is no such task.":
            failures.append(f"{width}px: the notice says {notice!r}")
        if page.locator(f"{SHOWN} main .empty").count():
            failures.append(f"{width}px: it still says Loading…")
        page.wait_for_timeout(4_500)
        # The document, the stream, and the question why it failed.
        if asked != ["GET", "GET", "HEAD"]:
            failures.append(f"{width}px: asked the boss {asked}")
        back = page.locator(f"{SHOWN} main > a")
        box = back.bounding_box() if back.count() == 1 else None
        # A finger tall where fingers tap: a phone's width.
        short = width in PHONES and box and box["height"] < FINGER - 0.5
        if not box or back.inner_text() != "Back to Pipelines" or short:
            failures.append(f"{width}px: no Back to Pipelines, a finger tall on a phone: {box}")
        else:
            back.click()
            page.wait_for_url(f"{base}/pipeline/{shell.FIRST}")
        page.close()
    assert not failures, "\n".join(failures)


# The views' rows: how wide each is, its views and the gaps between them, against the section.
VIEW_ROWS = """() => {
    const section = document.querySelector('.views');
    const gap = parseFloat(getComputedStyle(section).columnGap);
    const rows = {};
    for (const view of section.querySelectorAll('.view')) {
        const box = view.getBoundingClientRect();
        (rows[Math.round(box.top)] ??= []).push(box.width);
    }
    return {width: section.getBoundingClientRect().width,
            rows: Object.values(rows).map(widths => widths.reduce((a, b) => a + b) + gap * (widths.length - 1))};
}"""


def views_leave_no_gap(browser, base):
    failures = []
    for width in PHONES + [1280]:
        page = browser.new_page(viewport={"width": width, "height": 800})
        settle(page, f"{base}/pipeline/selftest?run={RUN}", ".view .xtick")
        views = page.evaluate(VIEW_ROWS)
        for filled in views["rows"]:
            if abs(filled - views["width"]) > 1:
                failures.append(
                    f"{width}px: a row of views fills {filled:.0f}px of {views['width']:.0f}"
                )
        page.close()
    assert not failures, "\n".join(failures)


FINISHED = "f1a15ed0-0000-4000-8000-000000000001"


def finished_task():
    """A task of a run that is over, as bettertest's own Install.artifact_mistakes ends up: carried
    over from an earlier run, on a worker with a long host name, three artifacts, and a log with a
    path too long for any phone. Its page has all three restart buttons."""
    run = running(UNDER_WAY, lambda s, t: "pass")
    run["state"] = "pass"
    task = run["stages"][2]["tasks"][7]
    task.update(
        id=FINISHED,
        started=1_000,
        ended=1_000 + 9 * 60_000 + 10_000,
        carried_from="5e1f7e57-0000-4000-8002-000000000007",
        tests={"total": 1520, "failed": 0},
    )
    path = (
        "/var/tmp/bettertest/tasks/"
        + FINISHED
        + "/src/target/x86_64-unknown-linux-musl/release/"
    )
    return {
        "now": 10_000_000,
        "run": run,
        "carried_from": RUN,
        "log_deleted": None,
        "artifacts_deleted": None,
        "stage": "Install",
        "task": task,
        "worker": "http://ci-worker-03.lab.example.com:7358",
        "lines": [
            {
                "stream": "bettertest",
                "line": "started container 3f1c2a9b8d7e6f5a4b3c2d1e0f9a8b7c",
            },
            {
                "stream": "stdout",
                "line": "copied " + path + "bettertest to /usr/local/bin/bettertest",
            },
            {
                "stream": "stderr",
                "line": "LookupError: " + "no_such_artifact_" * 12 + "here",
            },
            # As real-live's Reboot.fedora failed on 12/7, and one with no space in 1280px.
            {
                "stream": "stderr",
                "line": "RuntimeError: http://127.0.0.1:7358/vm/dc2a50f3683b4ff3a892996de40c6ba5/reboot"
                " said 500 Internal Server Error: vm dc2a50f3683b4ff3a892996de40c6ba5 did not"
                " reboot: ssh exited exit status: 255",
            },
            {"stream": "stderr", "line": "RuntimeError: " + "0123456789abcdef" * 16},
            {"stream": "bettertest", "line": "exit code 0"},
        ],
        "artifacts": [
            {"name": "bettertest_0.2.1_amd64.deb", "size": 7_340_032},
            {"name": "bettertest-0.2.1-1.x86_64.rpm", "size": 7_400_112},
            {
                "name": "playwright-report-chromium-and-webkit-at-320-and-390px.html",
                "size": 912,
            },
        ],
        "failures": [],
    }


FAILED = "f1a15ed0-0000-4000-8000-000000000002"


def failed_task():
    """A script of SQLite's tests that failed two of them, as select1 does once its expected results
    are wrong: the failures come a screen into its log, a screen of passing tests after them, then
    the summary naming them, which the pipedef gave tests() as well."""
    run = running(UNDER_WAY, lambda s, t: "pass")
    run["state"] = "fail"
    task = run["stages"][4]["tasks"][2]
    task.update(id=FAILED, state="fail", started=1_000, ended=1_060, tests={"total": 199, "failed": 2})
    passing = lambda part: "\n".join(f"select1-{part}.{n}... Ok" for n in range(150))
    failing = (
        "select1-1.4...\n! select1-1.4 expected: [12]\n! select1-1.4 got:      [11]\n"
        "select1-1.5...\n! select1-1.5 expected: [23]\n! select1-1.5 got:      [22]"
    )
    summary = "2 errors out of 199 tests on 1d30d80087e7 Linux 64-bit\n!Failures on these tests: select1-1.4 select1-1.5"
    return {
        "now": 10_000_000,
        "run": run,
        "carried_from": None,
        "log_deleted": None,
        "artifacts_deleted": None,
        "stage": "Check",
        "task": task,
        "worker": "http://[::1]:7358",
        "lines": [
            {"stream": "bettertest", "line": "$ /build/testfixture t/select1.test"},
            {"stream": "stdout", "line": passing(0) + "\n" + failing + "\n" + passing(2)},
            {"stream": "stdout", "line": summary},
            {"stream": "bettertest", "line": "199 tests, 2 failed"},
            {"stream": "bettertest", "line": "exit code 1"},
        ],
        "artifacts": [],
        "failures": ["select1-1.4", "select1-1.5"],
    }


FAILING = "f1a15ed0-0000-4000-8000-000000000003"


def failing_task():
    """select1 as its page shows it while it runs, before it fails: its log so far, no failures yet.
    Then, as events: the line its tests make, its failures, its exit code and its end (see
    failing_events)."""
    body = failed_task()
    body["task"].update(id=FAILING, state="running", ended=None, tests=None)
    body["run"]["state"] = "running"
    body.update(lines=body["lines"][:3], failures=[])
    return body


def failing_events():
    body = failed_task()
    where = {"pipeline": body["run"]["pipeline"], "run": body["run"]["id"], "task": FAILING}
    line = lambda text: {"Event": {"Log": {"task": FAILING, "line": {"stream": "bettertest", "line": text}}}}
    events = [
        line("199 tests, 2 failed"),
        {"Event": {"TaskTests": {**where, "tests": {"total": 199, "failed": 2}, "failures": body["failures"]}}},
        line("exit code 1"),
        {"Event": {"TaskState": {**where, "state": "fail", "at": 1_060}}},
    ]
    return [json.dumps(event).encode() for event in events]


# Where a failed task's log opened: the lines it marks, where the first is in the log's pane, and
# whether the log's end shows.
LOG_OPENED = """() => {
    const main = document.querySelector('.page:not([hidden]) main:not([hidden])');
    const pane = main.getBoundingClientRect();
    const marked = [...main.querySelectorAll('.log .failure')];
    const first = marked[0].getBoundingClientRect();
    const blocks = main.querySelectorAll('.log > div > div');
    return {
        marked: marked.map(m => m.textContent),
        top: first.top - pane.top,
        width: first.width,
        log: main.querySelector('.log').getBoundingClientRect().width,
        ground: getComputedStyle(marked[0]).backgroundColor,
        end: blocks[blocks.length - 1].getBoundingClientRect().top < pane.bottom,
    };
}"""


def a_failed_tasks_log_opens_at_its_first_failure(engines, base):
    """The 12/16 QA found select1's page opening at the log's end, its summary naming the failed
    tests, their own lines 210 lines up, found with Ctrl+F. The first line naming each failed test
    is marked, across the log, and the page opens with the first at the top."""
    failures = []
    for engine, browser in engines:
        for width in [320, 1280]:
            page = browser.new_page(viewport={"width": width, "height": 800})
            settle(page, f"{base}/task/{FAILED}", ".log .failure")
            got = page.evaluate(LOG_OPENED)
            page.close()
            where = f"{engine} at {width}px"
            if got["marked"] != ["select1-1.4...", "select1-1.5..."]:
                failures.append(f"{where}: the marked lines are {got['marked']}")
            if abs(got["top"]) > 1:
                failures.append(f"{where}: the first failure is {got['top']}px from the log's top")
            if got["end"]:
                failures.append(f"{where}: the log opened at its end")
            if abs(got["width"] - got["log"]) > 1 or got["ground"] == "rgba(0, 0, 0, 0)":
                failures.append(f"{where}: a marked line is {got['width']}px of {got['log']}px on {got['ground']}")
    assert not failures, "\n".join(failures)


def a_running_tasks_log_moves_to_its_first_failure(engines, base):
    """Watched as it runs, select1's page goes to its first failure once its failures come, and
    stays there as its last lines come: before each block of lines had a key, a line that came
    moved the others, and the log went back to its end."""
    failures = []
    for engine, browser in engines:
        for width in [320, 1280]:
            page = browser.new_page(viewport={"width": width, "height": 800})
            settle(page, f"{base}/task/{FAILING}", ".log")
            # The page's own text, so "fail" shows only once it failed.
            page.wait_for_function("() => document.querySelector('.page:not([hidden]) header .state.fail')")
            page.wait_for_timeout(300)
            got = page.evaluate(LOG_OPENED)
            page.close()
            where = f"{engine} at {width}px"
            if got["marked"] != ["select1-1.4...", "select1-1.5..."] or abs(got["top"]) > 1 or got["end"]:
                failures.append(f"{where}: the log stands at {got}")
    assert not failures, "\n".join(failures)


LONG_FAILED = "f1a15ed0-0000-4000-8000-000000000006"
LONG_FAILING = "f1a15ed0-0000-4000-8000-000000000007"
LONG_RUNNING = "f1a15ed0-0000-4000-8000-000000000008"


def long_log(task):
    """select1, had it printed 2,000 blocks, stdout and stderr in turn, its failed tests' first
    lines at blocks 700 and 1,500: several chunks of the log (CHUNK is 256 blocks) before the
    first, out of sight where the log opens, and more after it."""
    body = failed_task()
    body["task"]["id"] = task
    lines = [{"stream": ("stdout", "stderr")[i % 2], "line": f"line {i} ok"} for i in range(2_000)]
    lines[700]["line"] = "select1-1.4...\n! select1-1.4 expected: [12]"
    lines[1_500]["line"] = "select1-1.5...\n! select1-1.5 expected: [23]"
    body["lines"] = lines
    return body


def running_long_log(task, failures):
    body = long_log(task)
    body["task"].update(state="running", ended=None, tests=None)
    body["run"]["state"] = "running"
    body["failures"] = failures
    return body


def long_log_events(task, failures, lines):
    """What a running long log hears: its failures, if any, then `lines` new lines, one an event."""
    body = failed_task()
    where = {"pipeline": body["run"]["pipeline"], "run": body["run"]["id"], "task": task}
    events = []
    if failures:
        events.append({"Event": {"TaskTests": {**where, "tests": {"total": 199, "failed": 2}, "failures": failures}}})
    for n in range(lines):
        events.append({"Event": {"Log": {"task": task, "line": {"stream": "stdout", "line": f"new line {n}"}}}})
    return [json.dumps(event).encode() for event in events]


# Each chunk of the log: whether the browser may skip it out of sight. Those holding a failure's
# mark it never skips.
CHUNKS = """() => [...document.querySelector('.page:not([hidden]) .log').children].map(
    c => getComputedStyle(c).contentVisibility)"""


def a_long_logs_first_failure_opens_in_sight(engines, base):
    """Chunks out of sight are not laid out (content-visibility: auto) and stand at a guess of
    their height until drawn, but for those holding a failure, so a log of 2,000 blocks opens with
    its first failure, in its third chunk, at the top: finished, and running as its failures come,
    then more lines."""
    failures = []
    for engine, browser in engines:
        for width in [320, 1280]:
            for task, ready in [(LONG_FAILED, ".log .failure"), (LONG_FAILING, ".log")]:
                page = browser.new_page(viewport={"width": width, "height": 800})
                settle(page, f"{base}/task/{task}", ready)
                if task == LONG_FAILING:
                    page.wait_for_function("() => [...document.querySelectorAll('.log div')].some(b => b.textContent === 'new line 4')")
                    page.wait_for_timeout(500)
                chunks = page.evaluate(CHUNKS)
                got = page.evaluate(LOG_OPENED)
                page.close()
                where = f"{engine} {task[-1]} at {width}px"
                if chunks != ["auto", "auto", "visible", "auto", "auto", "visible", "auto", "auto"]:
                    failures.append(f"{where}: the chunks are {chunks}")
                if got["marked"] != ["select1-1.4...", "select1-1.5..."] or abs(got["top"]) > 1 or got["end"]:
                    failures.append(f"{where}: the log stands at {got}")
    assert not failures, "\n".join(failures)


def newest(n):
    """Whether the shown log has its nth new line."""
    return f"() => [...document.querySelectorAll('.log div')].some(b => b.textContent === 'new line {n}')"


# The log's newest block, where it is in the pane, and where the 1,000th block is, if there is one.
FOLLOWED = """() => {
    const main = document.querySelector('.page:not([hidden]) main:not([hidden])');
    const pane = main.getBoundingClientRect();
    const blocks = main.querySelectorAll('.log > div > div');
    const last = blocks[blocks.length - 1].getBoundingClientRect();
    return {
        newest: blocks[blocks.length - 1].textContent,
        bottom: pane.bottom - parseFloat(getComputedStyle(main).paddingBottom) - last.bottom,
        middle: blocks[1000] && blocks[1000].getBoundingClientRect().top - pane.top,
    };
}"""


def a_long_log_follows_its_end_until_scrolled_up(engines, base):
    """A running task's log of 2,000 blocks, most of its chunks never drawn, keeps its newest line
    at the bottom of the pane as lines come; scrolled up to its middle, it stays there as more
    come, though chunks below come into sight and take their own height."""
    failures = []
    for engine, browser in engines:
        for width in [320, 1280]:
            page = browser.new_page(viewport={"width": width, "height": 800})
            settle(page, f"{base}/task/{LONG_RUNNING}", ".log")
            page.wait_for_function(newest(5))
            page.wait_for_timeout(300)
            end = page.evaluate(FOLLOWED)
            page.evaluate("""() => document.querySelectorAll('.page:not([hidden]) .log > div > div')[1000]
                .scrollIntoView({block: 'center'})""")
            page.wait_for_timeout(300)
            up = page.evaluate(FOLLOWED)
            page.wait_for_function(newest(14))
            page.wait_for_timeout(300)
            later = page.evaluate(FOLLOWED)
            page.close()
            where = f"{engine} at {width}px"
            if not end["newest"].startswith("new line") or abs(end["bottom"]) > 1:
                failures.append(f"{where}: following, the log's end stands at {end}")
            if abs(later["middle"] - up["middle"]) > 1 or later["newest"] != "new line 14":
                failures.append(f"{where}: scrolled up, block 1000 moved from {up} to {later}")
    assert not failures, "\n".join(failures)


SHORT_RUNNING = "f1a15ed0-0000-4000-8000-000000000009"


def short_running_log():
    """A running task's log of 20 blocks, which its pane holds with room to spare."""
    body = running_long_log(SHORT_RUNNING, [])
    body["lines"] = body["lines"][:20]
    return body


def a_short_log_follows_its_end_as_it_outgrows_its_pane(engines, base):
    """A running task's log of 20 blocks gets 25 lines more, more than its pane holds, and keeps
    its newest line at the bottom of the pane. In WebKit, a pane of a fractional height (565.5px
    under a phone's header) that grew had its end at -1, not 0, and stopped following there: the
    log fell hundreds of pixels behind its newest line."""
    failures = []
    for engine, browser in engines:
        for width in [320, 1280]:
            page = browser.new_page(viewport={"width": width, "height": 800})
            settle(page, f"{base}/task/{SHORT_RUNNING}", ".log")
            page.wait_for_function(newest(24))
            page.wait_for_timeout(300)
            end = page.evaluate(FOLLOWED)
            page.close()
            if end["newest"] != "new line 24" or abs(end["bottom"]) > 1:
                failures.append(f"{engine} at {width}px: the log's end stands at {end}")
    assert not failures, "\n".join(failures)


LONG_PASSED = "f1a15ed0-0000-4000-8000-00000000000a"


def long_passed_log():
    """A task that passed after 2,000 blocks of log and named no failures: it opens at its end."""
    body = long_log(LONG_PASSED)
    body["task"].update(state="pass", tests=None)
    body["failures"] = []
    return body


def a_log_scrolled_up_stays_there_as_its_tab_hides(engines, base):
    """A finished task's log, scrolled up from its end, stays where it was through its tab going out
    of sight and coming back. The page noted whether its log was at its end at every message, a
    second passing among them, and the redraw its tab hiding brings used that: scrolled up less
    than a second before, the log went back to its end."""
    failures = []
    for engine, browser in engines:
        page = browser.new_page(viewport={"width": 1280, "height": 800})
        settle(page, f"{base}/task/{LONG_PASSED}", ".log")
        # A second passes, at the log's end.
        page.wait_for_timeout(1_200)
        page.evaluate("""() => {
            document.querySelectorAll('.page:not([hidden]) .log > div > div')[1000]
                .scrollIntoView({block: 'center'});
            Object.defineProperty(document, "hidden", { value: true, configurable: true });
            document.dispatchEvent(new Event("visibilitychange"));
        }""")
        page.wait_for_timeout(300)
        shell.hide_tab(page, False)
        page.wait_for_timeout(800)
        got = page.evaluate(FOLLOWED)
        page.close()
        if got["middle"] is None or abs(got["middle"] - 400) > 100:
            failures.append(f"{engine}: block 1000 stands at {got['middle']}px, not in the middle")
    assert not failures, "\n".join(failures)


PLAYWRIGHT = "f1a15ed0-0000-4000-8000-000000000004"
PUBLISHED = "f1a15ed0-0000-4000-8000-000000000005"
PLAYWRIGHT_TRACE = "data/f002d325073bf33078459d2b8bf5f2c4b0a846b4.zip"


def playwright_task(task, trace):
    """select1's page, had it published an artifact, and kept a Playwright report and named the
    trace to open unless `trace` is None."""
    body = failed_task()
    body["task"]["id"] = task
    body.update(artifacts=[{"name": "app.deb", "size": 4096}], playwright_trace=trace)
    return body


# The shown task page's main: whether it follows the log, and what it holds, in order; and
# whether the page lists artifacts.
TASK_MAIN = """() => {
    const page = document.querySelector('.page:not([hidden])');
    const main = page.querySelector('main');
    const frame = main.querySelector('iframe');
    return {
        follows: main.classList.contains('follow'),
        holds: [...main.children].map((e) => e.tagName.toLowerCase() + '.' + e.className),
        src: frame && frame.getAttribute('src'),
        top: main.scrollTop,
        artifacts: !!page.querySelector('.artifacts'),
    };
}"""


def a_playwright_task_opens_at_its_trace(browser, base):
    """A task with a Playwright trace shows the trace viewer at it, above its log, in one main
    that does not follow the log's end, and no artifacts; one without shows its artifacts and its
    log in a main that does."""
    failures = []
    page = browser.new_page(viewport={"width": 1280, "height": 800})
    settle(page, f"{base}/task/{PLAYWRIGHT}", "iframe.playwright")
    got = page.evaluate(TASK_MAIN)
    report = f"/{PLAYWRIGHT}/playwright-report"
    want = f"{report}/trace/index.html?trace="
    if got["follows"] or got["holds"] != ["iframe.playwright", "pre.log"] or got["top"] != 0:
        failures.append(f"with a trace: {got}")
    if got["artifacts"]:
        failures.append("with a trace, the page lists artifacts")
    src = got["src"] or ""
    if want not in src or not src.endswith(f"{report}/{PLAYWRIGHT_TRACE}") or ":7359/" not in src:
        failures.append(f"the trace is at {src}, not ...:7359{want}...{report}/{PLAYWRIGHT_TRACE}")
    settle(page, f"{base}/task/{PUBLISHED}", ".artifacts")
    got = page.evaluate(TASK_MAIN)
    if not got["follows"] or got["holds"] != ["pre.log"] or not got["artifacts"]:
        failures.append(f"without a trace: {got}")
    page.close()
    assert not failures, "\n".join(failures)


# The first of a run's totals, and the badge style of it.
TOTALS_HEAD = """() => {
    const totals = document.querySelector('.page:not([hidden]) main:not([hidden]) .totals');
    const first = totals.firstElementChild;
    const style = getComputedStyle(first);
    return {
        text: first.textContent,
        outline: style.outlineStyle,
        ground: style.backgroundColor,
        top: first.getBoundingClientRect().top - totals.getBoundingClientRect().top,
        cancelled: document.querySelectorAll('.page:not([hidden]) main:not([hidden]) .run-cancelled').length,
    };
}"""


def a_cancelled_run_says_so(browser, base):
    """Run 70e647 was cancelled, and its results said so only of its tasks ("1 cancelled"). Its
    totals start with "run cancelled", a badge, but not a failure's red; a run that failed for a
    task says nothing of the kind."""
    failures = []
    for width in [320, 1280]:
        page = browser.new_page(viewport={"width": width, "height": 800})
        settle(page, f"{base}/pipeline/cancelled?run={CANCELLED}", ".results")
        got = page.evaluate(TOTALS_HEAD)
        if (got["text"], got["outline"], got["ground"], got["top"]) != ("run cancelled", "solid", "rgba(0, 0, 0, 0)", 0):
            failures.append(f"{width}px: the totals start with {got}")
        settle(page, f"{base}/pipeline/selftest?run={RUN[:-1]}3", ".results")
        got = page.evaluate(TOTALS_HEAD)
        if got["cancelled"]:
            failures.append(f"{width}px: a failed run says it was cancelled: {got}")
        page.close()
    assert not failures, "\n".join(failures)


# What on the task page does not fit: anything past the right edge of the window or of the header's
# path (which clips), anything cut off within itself, and main or the page scrolling sideways.
TASK_PAGE_MISFITS = """() => {
    const misfits = [];
    const width = document.documentElement.clientWidth;
    if (document.documentElement.scrollWidth > width) {
        misfits.push(`the page is ${document.documentElement.scrollWidth}px wide in ${width}px`);
    }
    const main = document.querySelector('.page:not([hidden]) main:not([hidden])');
    if (main.scrollWidth > main.clientWidth) {
        misfits.push(`main scrolls sideways: ${main.scrollWidth}px in ${main.clientWidth}px`);
    }
    const context = document.querySelector('.page:not([hidden]) header .context').getBoundingClientRect();
    const shown = 'header .context *, .artifacts a, .artifacts a *, .note, .note *, .log > div';
    for (const e of document.querySelectorAll(shown)) {
        const box = e.getBoundingClientRect();
        if (box.width === 0) continue;
        const what = `${e.tagName.toLowerCase()}.${e.className} ${JSON.stringify(e.textContent.slice(0, 40))}`;
        const edge = e.closest('header') ? context.right : width;
        if (box.right > edge + 0.5) misfits.push(`${what} reaches ${box.right}px, past ${edge}px`);
        if (e.scrollWidth > e.clientWidth + 0.5 && getComputedStyle(e).display !== 'inline') {
            misfits.push(`${what} is cut off: ${e.scrollWidth}px in ${e.clientWidth}px`);
        }
    }
    return misfits;
}"""


# The restart group's own text and each of its buttons' boxes.
RESTART_GROUP = """() => {
    const group = document.querySelector('.page:not([hidden]) header .restart');
    return {
        label: group.firstChild.textContent,
        buttons: [...group.querySelectorAll('button')].map(b => {
            const r = b.getBoundingClientRect();
            return [r.left, r.top, r.width, r.height];
        }),
    };
}"""


def task_page_fits_a_phone(browser, base):
    failures = []
    for width in PHONES + [1280]:
        for touch in (False, True):
            context = browser.new_context(
                viewport={"width": width, "height": 800},
                is_mobile=touch,
                has_touch=touch,
            )
            page = context.new_page()
            settle(page, f"{base}/task/{FINISHED}", ".artifacts")
            where = f"{width}px{' touch' if touch else ''}"
            buttons = page.locator(f"{SHOWN} header .restart button").all_inner_texts()
            if buttons != ["Task", "Stage", "Run"]:
                failures.append(f"{where}: restart buttons {buttons}")
            # One line under their label, each a finger tall on a phone (the 12/7 QA found them
            # 30-35px, crowded, Restart Run wrapping onto a line of its own).
            group = page.evaluate(RESTART_GROUP)
            if not group["label"].startswith("Restart"):
                failures.append(f"{where}: the buttons have no label: {group}")
            if len({round(b[1]) for b in group["buttons"]}) != 1:
                failures.append(
                    f"{where}: the restart buttons take more than one line: {group}"
                )
            if width in PHONES and any(b[3] < FINGER - 0.5 for b in group["buttons"]):
                failures.append(
                    f"{where}: a restart button is under {FINGER}px tall: {group}"
                )
            for shown in ["on ci-worker-03.lab.example.com:7358", "9m 10s"]:
                if page.locator(f"{SHOWN} header .actions", has_text=shown).count() != 1:
                    failures.append(f"{where}: no {shown!r} in the header")
            failures += [f"{where}: {m}" for m in page.evaluate(TASK_PAGE_MISFITS)]
            # A size is one figure: "912 B" broke into "91" and "2 B" at 320px.
            sizes = page.locator(".artifacts .size").evaluate_all(
                "sizes => sizes.map(s => [s.textContent, s.getClientRects().length])"
            )
            failures += [f"{where}: {s} takes {n} lines" for s, n in sizes if n != 1]
            context.close()
    assert not failures, "\n".join(failures)


# The failed cell: its column, the color's box, how tall the color of the cells around it stands,
# and how many whole pixels across the middle of the row a tap lands on it.
FAILED_CELL = """() => {
    // A phone shows one cell a stage, or one a run.
    const shown = [...document.querySelectorAll('.grid .cell')].filter(c => c.getClientRects().length);
    const cell = shown.find(c => c.matches('.fail'));
    const a = cell;
    const box = cell.getBoundingClientRect();
    // A cell is its link, colored past its gap (padding-left) and, but for a failure, within its
    // padding above and below, which still takes taps.
    const style = (c) => getComputedStyle(c);
    const color = {width: box.width - parseFloat(style(cell).paddingLeft), height: parseFloat(style(cell).height)};
    const beside = Math.max(...shown.filter(c => c !== cell && c.matches('a')).map(c => parseFloat(style(c).height)));
    const y = box.top + box.height / 2;
    let across = 0;
    for (let x = Math.floor(box.left) - 40; x < box.right + 40; x++) {
        if (a.contains(document.elementFromPoint(x, y))) across++;
    }
    const failed = cell.closest('[role=row]').querySelector('.failed');
    const named = failed && failed.checkVisibility();
    return {column: box.width, row: box.height, width: color.width, height: color.height, beside, across,
            named: named ? failed.textContent : null, below: named ? failed.getBoundingClientRect().top - box.bottom : null,
            red: named && getComputedStyle(failed).color === getComputedStyle(a).backgroundColor};
}"""


def failures_stand_out_on_a_phone(browser, base):
    failures = []
    for width in PHONES:
        for touch in (False, True):
            context = browser.new_context(
                viewport={"width": width, "height": 800},
                is_mobile=touch,
                has_touch=touch,
            )
            page = context.new_page()
            settle(page, f"{base}/pipeline/selftest", ".grid a.cell.fail")
            cell = page.evaluate(FAILED_CELL)
            where = f"{width}px{' touch' if touch else ''}: {cell}"
            if cell["width"] < 10 - 0.5:
                failures.append(f"{where}: its red is under 10px wide")
            if cell["height"] < cell["row"] - 0.5 or cell["beside"] >= cell["height"]:
                failures.append(
                    f"{where}: it does not stand taller than the cells beside it"
                )
            if cell["across"] < FINGER - 1:
                failures.append(f"{where}: a tap lands on it {cell['across']}px across")
            if cell["named"] != "Install.intern" or not cell["red"]:
                failures.append(f"{where}: the run does not name what failed, in red")
            elif not -0.5 < cell["below"] < 1:
                failures.append(f"{where}: the name is not right under the row")
            context.close()
    # With a mouse, at a width where the cell's tooltip names it, the grid adds nothing.
    page = browser.new_page(viewport={"width": 1280, "height": 800})
    settle(page, f"{base}/pipeline/selftest", ".grid a.cell.fail")
    if page.locator(".grid .failed").is_visible():
        failures.append("1280px: the failed task is named under its row as well")
    page.close()
    assert not failures, "\n".join(failures)


# The header: the icons' boxes, New Run's or New Worker's, the mark's (null when hidden) and its own.
HEADER_ROW = """() => {
    const box = (e) => {
        const r = e && e.getBoundingClientRect();
        return r && r.width ? [r.left, r.top, r.width, r.height] : null;
    };
    return {
        icons: [...document.querySelectorAll('.page:not([hidden]) header .links .icon')].map(box),
        labels: [...document.querySelectorAll('.page:not([hidden]) header .links .icon')].map(e => e.getAttribute('aria-label')),
        button: box(document.querySelector('.page:not([hidden]) header .actions button.primary')),
        home: box(document.querySelector('.page:not([hidden]) header .home')),
        header: box(document.querySelector('.page:not([hidden]) header')),
    };
}"""


ICONS = ["Pipelines", "Workers", "Settings", "Users", "Secrets", "Log In"]


def buttons_sit_beside_the_icons_where_they_fit(browser, base):
    """New Run beside the icons at both widths (the 12/7 QA found it on a line of its own, the
    header 80px taller). New Worker, which would not fit there at 320px, heads the page instead,
    in the same place at both (the 12/7 QA found it squeezed under the icons at 320)."""
    failures = []
    workers = {}
    for touch in (False, True):
        for width in PHONES:
            context = browser.new_context(
                viewport={"width": width, "height": 800},
                is_mobile=touch,
                has_touch=touch,
            )
            page = context.new_page()
            settle(page, f"{base}/settings", "form.settings")
            icons = page.evaluate(HEADER_ROW)["icons"]
            for path, ready in [
                ("/pipeline/selftest", "header .actions button.primary"),
                ("/workers", "table.workers .worker"),
            ]:
                settle(page, f"{base}{path}", ready)
                got = page.evaluate(HEADER_ROW)
                where = f"{width}px{' touch' if touch else ''} {path}: {got}"
                if got["home"] is not None:
                    failures.append(f"{where}: the mark takes room on a phone")
                # A drawing alone says nothing to a screen reader: each icon names its page.
                if got["labels"] != ICONS:
                    failures.append(f"{where}: the icons are labelled {got['labels']}")
                for icon, before in zip(got["icons"], icons):
                    if icon[2] < FINGER or icon[3] < FINGER:
                        failures.append(f"{where}: an icon is under {FINGER}px")
                    if any(abs(a - b) > 0.5 for a, b in zip(icon, before)):
                        failures.append(
                            f"{where}: an icon moved from {before} on /settings"
                        )
                button, first = got["button"], got["icons"][0]
                # Six icons and New Run do not fit one 320px row, as for a logged-in admin before:
                # New Run goes on a line of its own below them, and nothing else may wrap.
                below = (
                    width == 320
                    and path != "/workers"
                    and button is not None
                    and button[1] >= first[1] + first[3]
                )
                rows = 10 + FINGER + 10 + 1 + (10 + FINGER if below else 0)
                if got["header"][3] > rows:
                    failures.append(f"{where}: the header takes more than {2 if below else 1} rows")
                if path == "/workers":
                    if button is not None:
                        failures.append(f"{where}: the header has a button")
                    workers[width, touch] = page.evaluate(MAIN_BUTTON)
                elif below:
                    if button[0] != 16:
                        failures.append(f"{where}: New Run below the icons starts at {button[0]}, not 16")
                elif (
                    abs(button[1] + button[3] / 2 - (first[1] + first[3] / 2)) > 1
                    or button[0] + button[2] > first[0]
                ):
                    failures.append(f"{where}: the button is not beside the icons")
            context.close()
    for (width, touch), box in workers.items():
        if box is None or box["text"] != "New Worker" or box["first"] is not True:
            failures.append(f"{width}px: the workers page starts with {box}")
        if box != workers[PHONES[0], touch]:
            failures.append(f"{width}px: New Worker is at {box}, at {workers[PHONES[0], touch]} at {PHONES[0]}px")
    assert not failures, "\n".join(failures)


# The first button in main, against main: where it is, and whether it comes before the list.
MAIN_BUTTON = """() => {
    const main = document.querySelector('.page:not([hidden]) main:not([hidden])');
    const button = main.querySelector('button');
    if (!button) return null;
    const [m, b] = [main, button].map(e => e.getBoundingClientRect());
    const list = main.querySelector('table');
    return {text: button.textContent, left: b.left - m.left, top: b.top - m.top, width: b.width, height: b.height,
            first: Boolean(list && button.compareDocumentPosition(list) & Node.DOCUMENT_POSITION_FOLLOWING)};
}"""


# New Run against the header's page part (its path and buttons) and the header itself.
NEW_RUN = """() => {
    const [button, context, header] = ['header .actions button.primary', 'header .context', 'header']
        .map(s => document.querySelector(s).getBoundingClientRect());
    return {start: button.left - context.left, left: button.left - header.left};
}"""


def new_run_starts_the_header(browser, base):
    """The 12/7 7pm QA found New Run at the left at 320px and the right at 390: with no path before
    it, it starts the header's page part at every width, at its left edge on a phone, where the
    mark goes, and right after the mark on a wider screen."""
    failures = []
    for width in PHONES + [1280]:
        for touch in (False, True) if width in PHONES else (False,):
            context = browser.new_context(
                viewport={"width": width, "height": 800},
                is_mobile=touch,
                has_touch=touch,
            )
            page = context.new_page()
            settle(page, f"{base}/pipeline/selftest", "header .actions button.primary")
            got = page.evaluate(NEW_RUN)
            where = f"{width}px{' touch' if touch else ''}: {got}"
            if abs(got["start"]) > 0.5:
                failures.append(f"{where}: New Run does not start the header's page part")
            if width in PHONES and abs(got["left"] - 16) > 0.5:
                failures.append(f"{where}: New Run is not at the header's left edge")
            context.close()
    assert not failures, "\n".join(failures)


# The workers table: each heading's name and whether it is an icon; each row's height, its cells'
# text and title, how many lines each cell's text takes, and whether it is cut short; and how wide
# the table is beside the room it has.
WORKERS_TABLE = """() => {
    const table = document.querySelector('table.workers');
    const lines = cell => {
        const range = document.createRange();
        range.selectNodeContents(cell);
        const rects = [...range.getClientRects()].filter(r => r.width && r.height);
        return new Set(rects.map(r => Math.round(r.top + r.height / 2))).size;
    };
    const shown = cell => cell.getBoundingClientRect().width > 0;
    // Cut short: wider than its box and clipped, or ending in an ellipsis.
    const cut = e => {
        const style = getComputedStyle(e);
        return (e.scrollWidth > e.clientWidth + 1 && style.overflowX !== 'visible') ||
            (style.textOverflow === 'ellipsis' && style.whiteSpace === 'nowrap' && e.scrollWidth > e.clientWidth + 1);
    };
    return {
        head: [...table.querySelectorAll('thead th')].map(th => ({
            name: th.getAttribute('aria-label'),
            title: th.getAttribute('title'),
            icon: !!th.querySelector('svg[aria-hidden=true]'),
            height: th.getBoundingClientRect().height,
        })),
        rows: [...table.querySelectorAll('tbody tr')].map(row => ({
            height: row.getBoundingClientRect().height,
            cells: [...row.cells].map(cell => ({
                text: cell.textContent,
                // What a phone writes before it, naming it.
                label: shown(cell) ? getComputedStyle(cell, '::before').content : 'none',
                title: cell.getAttribute('title'),
                shown: shown(cell),
                lines: lines(cell),
                cut: cut(cell) || [...cell.querySelectorAll('a')].some(cut),
            })),
        })),
        // A row as tall as its buttons and the padding around them: as tall as one line can make it.
        line: (() => {
            const cell = table.querySelector('tbody td.buttons');
            const style = getComputedStyle(cell);
            return cell.querySelector('button').getBoundingClientRect().height +
                parseFloat(style.paddingTop) + parseFloat(style.paddingBottom) + 1;
        })(),
        width: table.getBoundingClientRect().width,
        room: table.parentElement.clientWidth,
    };
}"""
RUNNING = "bettertest 5e1f7e Build.packages"
HEADINGS = ["Worker", "IP", "Arch", "Labels", "Version", "Busy", "Memory", "Disk", "Uptime", "Running", None]
# On a phone, what each worker shows, whole, by its cell's place: its name, memory, uptime; or,
# down, its name, why and since when.
PHONE_UP = {0: "ci-worker-03.lab.example.com", 6: "0.6/3.8 GiB", 8: "up 23h 59m"}
# How the last sweep went is no cell of its own, idle as that is: the Sweep button's name says it.
SWEEP = "Sweep (last swept 5m 00s ago, 3.0 GiB freed)"
PHONE_DOWN = {0: "http://10.20.0.7:7358", 2: "could not reach http://10.20.0.7:7358/events: connection refused"}


# Below this, each worker is a block; from it, a line: the narrowest at which a line has room for
# every short field whole.
WORKERS_LINE = 1250


def workers_fit(engines, base):
    """From 1250px, each worker a line, its long text cut short with an ellipsis: the 12/17
    workers page wrapped the running tasks and the sweep's status onto lines of their own, and the
    sweep's own column cut "swept 16h 07m ago" to "swep…" live. Below,
    each worker a block, nothing cut short: the 12/18 QA found the name, the disk and the running
    task cut to "be…", "18.8/…" and "bett…" at 320px, and the 12/20 QA every column cut to an
    ellipsis at 693px."""
    failures = []
    for name, engine in engines:
        for width in PHONES + [640, 693, 1024, WORKERS_LINE - 1, WORKERS_LINE, 1280]:
            for touch in (False, True) if width in PHONES else (False,):
                context = engine.new_context(
                    viewport={"width": width, "height": 800}, is_mobile=touch, has_touch=touch
                )
                page = context.new_page()
                settle(page, f"{base}/workers", "table.workers td.worker")
                got = page.evaluate(WORKERS_TABLE)
                where = f"{name} {width}px{' touch' if touch else ''}"
                names = [th["name"] for th in got["head"]]
                if names != HEADINGS:
                    failures.append(f"{where}: headings {names}")
                up, down = got["rows"]
                running, disk = up["cells"][9], up["cells"][7]
                if disk["text"] != "low 446/466 GiB":
                    failures.append(f"{where}: disk {disk}")
                sweep = page.locator("table.workers tr.up button[aria-label^=Sweep]")
                said = [sweep.get_attribute("title"), sweep.get_attribute("aria-label")]
                if said != [SWEEP, SWEEP]:
                    failures.append(f"{where}: Sweep is named {said}")
                if width >= WORKERS_LINE:
                    failures += one_line_a_worker(got, where)
                else:
                    failures += whole_in_a_block(got, where)
                if not running["shown"] or running["text"] != RUNNING:
                    failures.append(f"{where}: running {running}")
                if got["width"] > got["room"] + 0.5:
                    failures.append(f"{where}: the table is {got['width']}px wide in {got['room']}px")
                failures += [f"{where}: {m}" for m in page.evaluate(MISFITS)]
                context.close()
    assert not failures, "\n".join(failures)


def one_line_a_worker(got, where):
    failures = []
    for th in got["head"]:
        # Every heading named is an icon, titled for the pointer, but the uptime's.
        icon = th["name"] not in ("Uptime", None)
        if th["icon"] != icon or (icon and th["title"] != th["name"]):
            failures.append(f"{where}: heading {th}")
    up, down = got["rows"]
    if [up["cells"][0]["text"], up["cells"][1]["text"]] != ["ci-worker-03.lab.example.com", "10.20.0.5"]:
        failures.append(f"{where}: the worker up is {up['cells'][:2]}")
    if [down["cells"][0]["text"], down["cells"][1]["text"]] != ["http://10.20.0.7:7358", "10.20.0.7"]:
        failures.append(f"{where}: the worker down is {down['cells'][:2]}")
    # A running task shows whole at 1280px, where the 12/18 QA found it cut to "betterte…" (Running
    # had 75px).
    if where.endswith("1280px") and up["cells"][9]["cut"]:
        failures.append(f"{where}: the running task is cut short")
    # Every short field shows whole: the IP, arch, version, busy, memory and uptime (the 12/19 QA
    # found "up 57m 38s" cut to "up 57m …"), and the disk. Only the free text, the name, labels,
    # and what runs, may end in an ellipsis, their whole text in their title.
    for cell in [up["cells"][p] for p in (1, 2, 4, 5, 6, 7, 8)] + [down["cells"][1], down["cells"][3]]:
        if cell["cut"]:
            failures.append(f"{where}: {cell['text']!r} is cut short")
    heights = [row["height"] for row in got["rows"]]
    if max(heights) - min(heights) > 0.5 or max(heights) > got["line"] + 0.5:
        failures.append(f"{where}: rows {heights}px tall, a line {got['line']}px")
    for row in got["rows"]:
        for cell in row["cells"]:
            if cell["shown"] and cell["lines"] > 1:
                failures.append(f"{where}: {cell['text']!r} takes {cell['lines']} lines")
    return failures


def whole_in_a_block(got, where):
    failures = []
    up, down = got["rows"]
    for row, expected in ((up, PHONE_UP), (down, PHONE_DOWN)):
        for place, text in expected.items():
            cell = row["cells"][place]
            if not cell["shown"] or cell["text"] != text:
                failures.append(f"{where}: cell {place} is {cell}, not {text!r}")
    # Chromium gives `"memory "`, WebKit `"memory" " "`.
    labels = [up["cells"][p]["label"].replace('"', "").strip() for p in (6, 7)]
    if labels != ["memory", "disk"]:
        failures.append(f"{where}: memory and disk are labelled {labels}")
    for row in got["rows"]:
        for cell in row["cells"]:
            if cell["shown"] and cell["cut"]:
                failures.append(f"{where}: {cell['text']!r} is cut short")
    return failures


# What sticks out past the log: the page or main scrolling sideways, or a line of the log past the
# right edge of main's content; and how tall the longest line stands, in lines.
LOG_FITS = """() => {
    const misfits = [];
    const page = document.documentElement;
    if (page.scrollWidth > page.clientWidth) misfits.push(`the page is ${page.scrollWidth}px wide in ${page.clientWidth}px`);
    const main = document.querySelector('.page:not([hidden]) main:not([hidden])');
    if (main.scrollWidth > main.clientWidth) misfits.push(`main scrolls sideways: ${main.scrollWidth}px in ${main.clientWidth}px`);
    const log = document.querySelector('.log');
    const edge = log.getBoundingClientRect().right;
    if (edge > main.getBoundingClientRect().left + main.clientWidth) misfits.push(`the log reaches ${edge}px`);
    let tallest = 0;
    for (const line of log.querySelectorAll(':scope > div > div')) {
        const box = line.getBoundingClientRect();
        if (box.right > edge + 0.5) misfits.push(`${JSON.stringify(line.textContent.slice(0, 30))} reaches ${box.right}px, past ${edge}px`);
        tallest = Math.max(tallest, Math.round(box.height / parseFloat(getComputedStyle(line).lineHeight)));
    }
    return {misfits, tallest};
}"""


def long_log_lines_wrap_in_the_log(engines, base):
    """The 12/7 7pm QA suspected a long RuntimeError line of the log ran past a 1280px window. At
    every width, in Chromium and WebKit, every line of the log wraps inside it."""
    failures = []
    for name, engine in engines:
        for width in PHONES + [1280]:
            page = engine.new_page(viewport={"width": width, "height": 800})
            settle(page, f"{base}/task/{FINISHED}", ".log")
            got = page.evaluate(LOG_FITS)
            where = f"{name} {width}px"
            failures += [f"{where}: {m}" for m in got["misfits"]]
            # The unbroken line is longer than 1280px of the log's type: it wraps there too.
            if got["tallest"] < 2:
                failures.append(f"{where}: no line of the log wraps")
            page.close()
    assert not failures, "\n".join(failures)


# Words of the log broken across lines though they would fit on one: a word's pieces stand on more
# than one line, and together are narrower than the log.
BROKEN_WORDS = """() => {
    const log = document.querySelector('.log');
    const room = log.clientWidth;
    const broken = [];
    const walker = document.createTreeWalker(log, NodeFilter.SHOW_TEXT);
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
        for (const word of node.data.matchAll(/\\S+/g)) {
            const range = document.createRange();
            range.setStart(node, word.index);
            range.setEnd(node, word.index + word[0].length);
            const rects = [...range.getClientRects()].filter(r => r.width);
            const lines = new Set(rects.map(r => Math.round(r.top))).size;
            const width = rects.reduce((sum, r) => sum + r.width, 0);
            if (lines > 1 && width < room) broken.push(word[0]);
        }
    }
    return broken;
}"""


def log_words_wrap_whole(engines, base):
    """The 12/19 QA found a pending task's log at 390px breaking "connecting" into "connecti" and
    "ng": at a phone's width, in Chromium and WebKit, a word that fits on a line is never broken
    across two, while a token longer than the log still wraps inside it."""
    failures = []
    for name, engine in engines:
        for width in PHONES:
            for task in (WAITING, FINISHED):
                page = engine.new_page(viewport={"width": width, "height": 800})
                settle(page, f"{base}/task/{task}", ".log")
                where = f"{name} {width}px {task[:6]}"
                failures += [f"{where}: {word!r} is broken across lines" for word in page.evaluate(BROKEN_WORDS)]
                failures += [f"{where}: {m}" for m in page.evaluate(LOG_FITS)["misfits"]]
                page.close()
    assert not failures, "\n".join(failures)


def loading_says_so_until_the_runs_arrive(browser, base):
    failures = []
    for width in PHONES:
        page = browser.new_page(viewport={"width": width, "height": 800})
        held = []
        page.route("**/api/events?*", lambda route: held.append(route))
        page.goto(f"{base}/pipeline/selftest")
        page.wait_for_selector("body[data-started] main .empty")
        page.wait_for_timeout(300)
        main = page.inner_text("main")
        if main != "Loading…":
            failures.append(f"{width}px: main says {main!r}")
        if page.locator(".grid").count():
            failures.append(f"{width}px: an empty grid shows")
        if not held:
            failures.append(
                f"{width}px: the snapshot was not held, so this checks nothing"
            )
        for route in held:
            route.abort()
        page.close()
    assert not failures, "\n".join(failures)


# Anything shown past the window's right edge (or the header path's, which clips), cut off within
# itself, or the page scrolling sideways. The grid's names and the charts have checks of their own.
# A table cell that ends in an ellipsis is cut short on purpose (its title holds the rest), so only
# the cell itself has to fit.
MISFITS = """() => {
    const misfits = [];
    const width = document.documentElement.clientWidth;
    if (document.documentElement.scrollWidth > width) {
        misfits.push(`the page is ${document.documentElement.scrollWidth}px wide in ${width}px`);
    }
    const context = document.querySelector('.page:not([hidden]) header .context')?.getBoundingClientRect();
    for (const e of document.querySelectorAll('.page:not([hidden]) header *, main *, nav.tabs *')) {
        if (!e.textContent.trim() || !e.checkVisibility() || e.closest('svg, .grid .head, .view')) continue;
        const cell = e.closest('td, th');
        const ellipsis = cell && getComputedStyle(cell).textOverflow === 'ellipsis';
        if (ellipsis && e !== cell) continue;
        const box = e.getBoundingClientRect();
        if (box.width === 0) continue;
        const what = `${e.tagName.toLowerCase()}.${e.className} ${JSON.stringify(e.textContent.slice(0, 40))}`;
        const edge = e.closest('header .context') ? context.right : width;
        if (box.right > edge + 0.5) misfits.push(`${what} reaches ${box.right}px, past ${edge}px`);
        if (!ellipsis && e.scrollWidth > e.clientWidth + 0.5 && getComputedStyle(e).display !== 'inline') {
            misfits.push(`${what} is cut off: ${e.scrollWidth}px in ${e.clientWidth}px`);
        }
    }
    return misfits;
}"""


def no_page_is_cut_off_on_a_phone(browser, base):
    pages = [
        ("/pipeline/selftest", ".grid a.cell"),
        (f"/pipeline/selftest?run={RUN}", ".results"),
        (f"/pipeline/selftest?run={UNDER_WAY}", ".results"),
        (f"/task/{FINISHED}", ".artifacts"),
        ("/workers", "table.workers .worker"),
        ("/settings", "form.settings"),
        ("/users", "form.add"),
        ("/login", "form.login"),
    ]
    failures = []
    for width in PHONES:
        for touch in (False, True):
            context = browser.new_context(
                viewport={"width": width, "height": 800},
                is_mobile=touch,
                has_touch=touch,
            )
            page = context.new_page()
            for path, ready in pages:
                settle(page, f"{base}{path}", ready)
                where = f"{width}px{' touch' if touch else ''} {path}"
                failures += [f"{where}: {m}" for m in page.evaluate(MISFITS)]
            context.close()
    assert not failures, "\n".join(failures)


# Up and down, so the workers page has its table, and a Forget button on each row. The one up runs a
# task whose name, and has a disk whose state, is longer than any phone, and uses under a GiB of
# its memory, which once read "616.1 MiB/3.8 GiB", cut short on a line.
WORKERS = {
    # Up a day but a minute, down an hour but a few seconds: the widest uptimes of two units.
    "now": 100_000_000,
    "workers": [
        {
            "url": "http://10.20.0.5:7358",
            "info": {
                "hostname": "ci-worker-03.lab.example.com",
                "arch": "x86_64",
                "version": "0.2.1",
                "labels": ["x86", "kvm", "playwright"],
                "capacity": 8,
            },
            "since": 13_660_000,
            "problem": None,
            "tasks": [
                {
                    "id": FINISHED,
                    "pipeline": "bettertest",
                    "run": RUN,
                    "stage": "Build",
                    "task": "packages",
                },
            ],
            "stats": {
                "memory_total": 4_096_000_000,
                "memory_available": 3_450_000_000,
                "disk_total": 500_000_000_000,
                "disk_available": 21_000_000_000,
                "sweep": "idle",
                "swept": {"at": 99_700_000, "freed": 3_200_000_000},
            },
        },
        {
            "url": "http://10.20.0.7:7358",
            "info": None,
            "since": 96_542_000,
            "problem": "could not reach http://10.20.0.7:7358/events: connection refused",
            "tasks": [],
        },
    ],
}

def memory_under_a_gib_shows_whole(browser, base):
    """At 1280px, where a worker is a line, memory under a GiB used reads in the total's unit,
    whole: since #263 it read "616.1 MiB/3.8 GiB", which its column cut to "603.9 MiB/3…" live."""
    context = browser.new_context(viewport={"width": 1280, "height": 800})
    page = context.new_page()
    settle(page, f"{base}/workers", "table.workers td.worker")
    cell = page.evaluate("""() => {
        const cell = document.querySelector('table.workers tbody td[data-label=memory]');
        return {text: cell.textContent, title: cell.title, scroll: cell.scrollWidth, client: cell.clientWidth};
    }""")
    context.close()
    want = {"text": "0.6/3.8 GiB", "title": "0.6 GiB of 3.8 GiB used"}
    assert {k: cell[k] for k in want} == want and cell["scroll"] <= cell["client"], cell


# The disk cell of the worker up: its text, and where its low badge and its figure lie, each in
# the lines it takes and whether it reaches past the room the cell's padding leaves, less the
# ellipsis's own where the cell's text goes on past it (the ellipsis covers what it lands on).
LOW_DISK = """() => {
    const cell = document.querySelector('table.workers tbody td[data-label=disk]');
    const box = cell.getBoundingClientRect();
    const goesOn = cell.scrollWidth > cell.clientWidth;
    const ellipsis = document.createElement('span');
    ellipsis.textContent = '\u2026';
    cell.append(ellipsis);
    const room = goesOn ? ellipsis.getBoundingClientRect().width : 0;
    ellipsis.remove();
    const edge = box.left + cell.clientLeft + cell.clientWidth - parseFloat(getComputedStyle(cell).paddingRight) - room;
    const figure = [...cell.childNodes].find(n => n.nodeType === Node.TEXT_NODE && n.textContent.includes('/'));
    const range = document.createRange();
    range.selectNodeContents(figure);
    const badge = cell.querySelector('.state.low');
    const place = (rects) => ({
        lines: new Set(rects.map(r => Math.round(r.top))).size,
        cut: rects.some(r => r.right > edge + 0.5),
    });
    return {
        text: cell.textContent,
        sweeping: cell.closest('tr').querySelector('.sweeping')?.textContent ?? '',
        figure: {text: figure.textContent, ...place([...range.getClientRects()])},
        badge: badge && {text: badge.textContent, ...place([...badge.getClientRects()])},
        page: [document.documentElement.scrollWidth, document.documentElement.clientWidth],
        // On a line, the cells that must show whole, to a fraction of a pixel (scrollWidth rounds:
        // "down 57m 38s" read "down 57m 3…" at 1250px with a scrollWidth no wider than its cell).
        // A sweep under way goes first among the running tasks and takes their room: they may end
        // in an ellipsis then, titled, and workers_page.py holds the sweep itself whole.
        cut: [...document.querySelectorAll('table.workers tbody tr')].flatMap(row =>
            [...row.children].filter(td => !td.matches('.worker, .labels, .problem, .tasks:has(.sweeping)'))
        ).filter(td => {
            const range = document.createRange();
            range.selectNodeContents(td);
            // From its box, not clientWidth, which rounds: WebKit's columns are fractions of a pixel.
            const style = getComputedStyle(td);
            const right = td.getBoundingClientRect().right - parseFloat(style.borderRightWidth) - parseFloat(style.paddingRight);
            return range.getBoundingClientRect().right > right + 0.01;
        }).map(td => td.textContent),
    };
}"""


def a_low_disks_figure_shows_whole(engines, base):
    """At 1280px a low disk read "low 446/…": its badge took its column's room, and the ellipsis
    cut the figure, just when it matters most. From 320px to 1280px, low and whether it is swept,
    waiting or sweeping, the badge and the whole figure show on one line, and a sweep under way
    says so whole, before what runs on it. On a line, no other short field nor the running task is
    cut for it, and the page never scrolls sideways."""
    sweeps = {
        "swept": ("idle", None),
        "never swept": ("idle", None),
        "waiting": ("waiting", "waiting to sweep"),
        "sweeping": ("sweeping", "sweeping"),
    }
    failures = []
    try:
        for state, (sweep, says) in sweeps.items():
            workers = copy.deepcopy(WORKERS)
            stats = workers["workers"][0]["stats"]
            stats["sweep"] = sweep
            if state == "never swept":
                stats["swept"] = None
            shell.WORKERS = shell.part("Workers", workers)
            want = "low 446/466 GiB"
            for name, engine in engines:
                for width in PHONES + [640, 693, 1024, WORKERS_LINE - 1, WORKERS_LINE, 1280]:
                    for touch in (False, True) if width in PHONES else (False,):
                        context = engine.new_context(
                            viewport={"width": width, "height": 800}, is_mobile=touch, has_touch=touch
                        )
                        page = context.new_page()
                        settle(page, f"{base}/workers", "table.workers td.worker")
                        got = page.evaluate(LOW_DISK)
                        context.close()
                        where = f"{state}, {name} {width}px{' touch' if touch else ''}"
                        whole = {"lines": 1, "cut": False}
                        if got["text"] != want or got["sweeping"] != (says or ""):
                            failures.append(f"{where}: the disk reads {got['text']!r}, then {got['sweeping']!r}")
                        if got["figure"] != {"text": "446/466 GiB", **whole}:
                            failures.append(f"{where}: the figure is {got['figure']}")
                        if got["badge"] != {"text": "low", **whole}:
                            failures.append(f"{where}: the low badge is {got['badge']}")
                        if width >= WORKERS_LINE and got["cut"]:
                            failures.append(f"{where}: cut short: {got['cut']}")
                        if got["page"][0] > got["page"][1]:
                            failures.append(f"{where}: the page is {got['page'][0]}px wide in {got['page'][1]}px")
    finally:
        shell.WORKERS = shell.part("Workers", WORKERS)
    assert not failures, "\n".join(failures)


# Each settings row: how many lines its words take, from the tops of its text and input.
SETTINGS_ROWS = """() => [...document.querySelectorAll('form.settings label')].map(label => {
    const range = document.createRange();
    range.selectNodeContents(label);
    const tops = new Set([...range.getClientRects()].map(r => Math.round(r.top + r.height / 2)));
    return {text: label.textContent, lines: tops.size, height: label.getBoundingClientRect().height};
})"""


def settings_rows_keep_one_line(browser, base):
    """The 12/7 QA found "days" of the artifacts row on a line of its own at 320px."""
    failures = []
    for width in PHONES:
        for touch in (False, True):
            context = browser.new_context(
                viewport={"width": width, "height": 800},
                is_mobile=touch,
                has_touch=touch,
            )
            page = context.new_page()
            settle(page, f"{base}/settings", "form.settings")
            rows = page.evaluate(SETTINGS_ROWS)
            if len(rows) != 2:
                failures.append(f"{width}px: {rows}")
            for row in rows:
                if row["height"] > FINGER + 1:
                    failures.append(f"{width}px{' touch' if touch else ''}: {row}")
            context.close()
    assert not failures, "\n".join(failures)


def forget_takes_a_finger(engines, base):
    """The 12/7 QA found Forget 40x30px on a phone, and the 12/7 7pm QA about 58x42px: in Chromium
    and WebKit (an iPhone's), with a touch screen or a narrow window, it is 44px or more each way."""
    failures = []
    for name, engine in engines:
        for width in PHONES:
            for touch in (False, True):
                context = engine.new_context(
                    viewport={"width": width, "height": 800},
                    is_mobile=touch,
                    has_touch=touch,
                )
                page = context.new_page()
                settle(page, f"{base}/workers", "table.workers .worker")
                boxes = page.locator("table.workers button[aria-label=Forget]").evaluate_all(
                    "buttons => buttons.map(b => [b.getBoundingClientRect().width, b.getBoundingClientRect().height])"
                )
                where = f"{name} {width}px{' touch' if touch else ''}"
                if len(boxes) != 2:
                    failures.append(f"{where}: {len(boxes)} Forget buttons")
                for w, h in boxes:
                    if w < FINGER - 0.5 or h < FINGER - 0.5:
                        failures.append(f"{where}: Forget is {w}x{h}px")
                context.close()
    assert not failures, "\n".join(failures)


def users_form_only_for_admins(browser, base):
    """Logged out below admin, the boss refuses the users. The page says why, and offers no form it
    would refuse too (the 12/7 QA found Add User under the error)."""
    failures = []
    me, users = shell.ME, shell.USERS
    shell.ME = b'{"name":"logged out","role":"read","logged_in":false}'
    shell.USERS = None
    try:
        for width in PHONES:
            page = browser.new_page(viewport={"width": width, "height": 800})
            settle(page, f"{base}/users", "pre.notice")
            notice = page.inner_text("pre.notice")
            if "admin" not in notice:
                failures.append(f"{width}px: the notice says {notice!r}")
            shown = page.locator(f"{SHOWN} main :is(form, input, select, table)").count()
            if shown:
                failures.append(
                    f"{width}px: {shown} form controls or tables under the refusal"
                )
            # The 12/11 QA found the refusal alone, with no way on.
            login = page.locator(f"{SHOWN} main > a")
            box = login.bounding_box() if login.count() == 1 else None
            if not box or login.inner_text() != "Log In" or box["height"] < FINGER - 0.5:
                failures.append(f"{width}px: no Log In a finger tall under the refusal: {box}")
            else:
                login.click()
                page.wait_for_url(f"{base}/login?next=/users")
                page.wait_for_selector("form.login")
            page.close()
    finally:
        shell.ME, shell.USERS = me, users
    page = browser.new_page(viewport={"width": 390, "height": 800})
    settle(page, f"{base}/users", "form.add button.primary")
    page.close()
    assert not failures, "\n".join(failures)


# Every cell that has a page: its link's name, and where it goes.
CELL_LINKS = """() => [...document.querySelectorAll('.grid a:not(.whole) > .cell')].map(a => ({
    name: a.title, href: a.getAttribute('href'), column: a.getBoundingClientRect().width,
}))"""


def hidden_task_names_are_a_tap_away(browser, base):
    """At 320 and 390 the stages are too narrow to name their tasks. Each cell still names its task
    (the link's title, its accessible name) and links the task's page, which shows the name."""
    failures = []
    for width in PHONES:
        page = browser.new_page(viewport={"width": width, "height": 800})
        settle(page, f"{base}/pipeline/selftest", ".grid a.cell")
        if page.locator(".grid .task span:visible").count():
            failures.append(f"{width}px: task names show, so this checks nothing")
        tasks = [t for _, names in STAGES for t in names]
        for link in page.evaluate(CELL_LINKS):
            name = link["name"].split(":")[0]
            if name not in tasks or not link["href"].startswith("/task/"):
                failures.append(f"{width}px: {link}")
        failed = page.locator(".grid :not(.whole) > a.cell.fail")
        if not failed.get_attribute("title").startswith("intern: fail in "):
            failures.append(
                f"{width}px: the failed cell is {failed.get_attribute('title')!r}"
            )
        page.close()
    assert not failures, "\n".join(failures)


def cut_short_task():
    """Build.packages of the cancelled run, as its page loads it: it ran 27s, then the cancel cut it
    short, and its log says so."""
    run = cancelled()["runs"][0]
    task = run["stages"][1]["tasks"][0]
    return {
        "now": 30_000,
        "run": run,
        "carried_from": None,
        "log_deleted": None,
        "artifacts_deleted": None,
        "stage": "Build",
        "task": task,
        "worker": "http://127.0.0.1:7358",
        "lines": [
            {"stream": "stderr", "line": "   Compiling brotli v8.0.4"},
            {"stream": "bettertest", "line": "cancelled: master @ b81c6f4 replaced it"},
        ],
        "artifacts": [],
        "failures": [],
    }


CUT_SHORT = cut_short_task()["task"]["id"]

# Each cell of the grid's first run, which stands for the tasks alike beside each other: its tag,
# its link and its tooltip.
GRID_CELLS = """() => [...document.querySelector('.grid > :not(.head) .run').parentElement
    .querySelectorAll('.cell')].map(c => [c.tagName.toLowerCase(), c.getAttribute('href'), c.title])"""


def a_cut_short_task_says_cancelled(engines, base):
    """Run 072b6a was cancelled 5m 36s into Build.packages. Its results called that task cancelled,
    but its own page said "skipped", and its cell on the grid was no link, so its log, which says
    why it stopped, was out of reach from there (the 12/17 QA). It is cancelled everywhere, and its
    cell opens it; a task that never ran is still skipped, and no link."""
    failures = []
    for name, browser in engines:
        for width in [320, 1280]:
            page = browser.new_page(viewport={"width": width, "height": 800})
            settle(page, f"{base}/task/{CUT_SHORT}", f"{SHOWN} header .context .state")
            state = page.inner_text(f"{SHOWN} header .context .state")
            if state != "cancelled":
                failures.append(f"{name} {width}px: the task's page calls it {state!r}")
            page.close()
        page = browser.new_page(viewport={"width": 1280, "height": 800})
        settle(page, f"{base}/pipeline/cancelled", ".grid a.cell")
        # Build.packages's cell, then the one of the tasks after it.
        cells = page.evaluate(GRID_CELLS)
        at = next((n for n, cell in enumerate(cells) if cell[2].startswith("packages: ")), len(cells) - 2)
        packages = cells[at]
        if packages != ["a", f"/task/{CUT_SHORT}", "packages: cancelled in 27s"]:
            failures.append(f"{name}: the cut-short task's cell is {packages}")
        if cells[at + 1] != ["span", None, ""]:
            failures.append(f"{name}: a task that never ran has the cell {cells[at + 1]}")
        link = page.locator(f'.grid a[href="/task/{CUT_SHORT}"]')
        if link.count():
            link.click()
            page.wait_for_selector(f"{SHOWN} .log .bettertest")
            # Its text, whether or not the browser has laid out its chunk of the log yet.
            last = page.text_content(f"{SHOWN} .log .bettertest")
            if last != "cancelled: master @ b81c6f4 replaced it":
                failures.append(f"{name}: its cell opened a log ending {last!r}")
        page.close()
    assert not failures, "\n".join(failures)


# For each heading of the results with figures under it: the left edges of its words and of each
# figure's.
FIGURE_EDGES = """() => {
    const left = e => { const r = document.createRange(); r.selectNodeContents(e); return r.getBoundingClientRect().left; };
    const heads = [...document.querySelectorAll('.page:not([hidden]) .results th')];
    return heads.map((th, i) => [th.textContent, left(th),
        [...document.querySelectorAll(`.page:not([hidden]) .results td:nth-child(${i + 1}).number`)]
            .filter(td => td.textContent).map(left)]).filter(([, , figures]) => figures.length);
}"""


def figures_stand_under_their_headings(browser, base):
    """Took, Tests and Failed headed their columns from the left while their figures stood at the
    right, so "16s" ended under the start of "Tests" (the 12/17 QA). Each heading starts where its
    figures do."""
    failures = []
    page = browser.new_page(viewport={"width": 1280, "height": 800})
    settle(page, f"{base}/pipeline/selftest?run={RUN}", ".results td.number")
    columns = page.evaluate(FIGURE_EDGES)
    if [heading for heading, _, _ in columns] != ["Took", "Tests", "Failed"]:
        failures.append(f"the columns with figures are {columns}")
    for heading, edge, figures in columns:
        if any(abs(figure - edge) > 1 for figure in figures):
            failures.append(f"{heading!r} starts at {edge:.0f}px, its figures at {sorted(set(round(f) for f in figures))}")
    page.close()
    assert not failures, "\n".join(failures)


def pages_load_without_complaints(engines, base):
    """Chromium warned on every page that the wasm's preload carried an integrity hash it ignores
    (the 12/17 QA). No page says anything in the console as it loads."""
    failures = []
    paths = [
        "/pipeline/selftest",
        f"/pipeline/selftest?run={RUN}",
        f"/task/{FINISHED}",
        "/workers",
        "/settings",
        "/users",
        "/login",
    ]
    for name, browser in engines:
        for path in paths:
            page = browser.new_page(viewport={"width": 1280, "height": 800})
            said = []
            page.on("console", lambda m: m.type in ("error", "warning") and said.append(f"{m.type}: {m.text}"))
            page.on("pageerror", lambda e: said.append(f"error: {e}"))
            settle(page, base + path, "body[data-started]")
            page.wait_for_timeout(500)
            failures += [f"{name} {path}: {s}" for s in said]
            page.close()
    assert not failures, "\n".join(failures)


def main():
    shell.require_fresh_dist()
    shell.PIPELINES["selftest"] = shell.part("Pipeline", body())
    shell.PIPELINES["many_stages"] = shell.part("Pipeline", pipeline_page.body())
    shell.PIPELINES["cancelled"] = shell.part("Pipeline", cancelled())
    shell.TASKS[WAITING] = shell.snapshot(waiting_task())
    shell.TASKS[FINISHED] = shell.snapshot(finished_task())
    shell.TASKS[CUT_SHORT] = shell.snapshot(cut_short_task())
    shell.TASKS[FAILED] = shell.snapshot(failed_task())
    shell.TASKS[FAILING] = shell.snapshot(failing_task())
    shell.TASK_EVENTS[FAILING] = failing_events()
    failed_tests = ["select1-1.4", "select1-1.5"]
    shell.TASKS[LONG_FAILED] = shell.snapshot(long_log(LONG_FAILED))
    shell.TASKS[LONG_FAILING] = shell.snapshot(running_long_log(LONG_FAILING, []))
    shell.TASK_EVENTS[LONG_FAILING] = long_log_events(LONG_FAILING, failed_tests, 5)
    shell.TASKS[LONG_RUNNING] = shell.snapshot(running_long_log(LONG_RUNNING, []))
    shell.TASK_EVENTS[LONG_RUNNING] = long_log_events(LONG_RUNNING, [], 15)
    shell.TASKS[SHORT_RUNNING] = shell.snapshot(short_running_log())
    shell.TASK_EVENTS[SHORT_RUNNING] = long_log_events(SHORT_RUNNING, [], 25)
    shell.TASKS[LONG_PASSED] = shell.snapshot(long_passed_log())
    shell.TASKS[PLAYWRIGHT] = shell.snapshot(playwright_task(PLAYWRIGHT, PLAYWRIGHT_TRACE))
    shell.TASKS[PUBLISHED] = shell.snapshot(playwright_task(PUBLISHED, None))
    shell.RUN = RUN
    shell.VIEWS = json.dumps(VIEWS).encode()
    shell.WORKERS = shell.part("Workers", WORKERS)
    server, base = shell.start_server()
    from playwright.sync_api import sync_playwright

    failed = 0
    try:
        with sync_playwright() as playwright:
            browser = playwright.chromium.launch(
                args=["--no-sandbox", "--disable-dev-shm-usage"]
            )
            # Playwright hides scrollbars; these see the ones a desktop browser draws.
            scrollbars = playwright.chromium.launch(
                args=["--no-sandbox", "--disable-dev-shm-usage"],
                ignore_default_args=["--hide-scrollbars"],
            )
            webkit = playwright.webkit.launch()
            engines = [("chromium", browser), ("webkit", webkit)]
            tests = [
                (
                    cells_take_a_finger_at_a_phones_width,
                    engines + [("chromium with scrollbars", scrollbars)],
                ),
                (stage_names_rise_from_their_stage, browser),
                (paths_keep_to_a_line, browser),
                (running_runs_offer_cancel, browser),
                (separators_never_dangle, browser),
                (paths_start_with_their_first_crumb, engines),
                (one_main_a_page, engines),
                (
                    stage_links_stay_by_their_names,
                    engines + [("chromium with scrollbars", scrollbars)],
                ),
                (totals_stay_whole, scrollbars),
                (only_failures_are_badges, browser),
                (grid_scrollbar_keeps_its_own_lane, scrollbars),
                (charts_name_every_bar, engines),
                (chart_labels_stay_in_their_chart, engines),
                (charts_wait_for_their_font, engines),
                (charts_say_each_time_once, browser),
                (chart_text_reads_on_a_phone, browser),
                (unknown_runs_say_why, browser),
                (task_rows_lay_out_alike, browser),
                (task_names_stay_whole, engines),
                (a_tasks_state_is_a_word_of_its_own, engines),
                (views_leave_no_gap, browser),
                (task_page_fits_a_phone, browser),
                (failures_stand_out_on_a_phone, browser),
                (buttons_sit_beside_the_icons_where_they_fit, browser),
                (new_run_starts_the_header, browser),
                (workers_fit, engines),
                (memory_under_a_gib_shows_whole, browser),
                (a_low_disks_figure_shows_whole, engines),
                (long_log_lines_wrap_in_the_log, engines),
                (log_words_wrap_whole, engines),
                (loading_says_so_until_the_runs_arrive, browser),
                (no_page_is_cut_off_on_a_phone, browser),
                (settings_rows_keep_one_line, browser),
                (forget_takes_a_finger, engines),
                (users_form_only_for_admins, browser),
                (hidden_task_names_are_a_tap_away, browser),
                (a_tasks_time_reads_as_its_own, browser),
                (missing_tasks_say_so, browser),
                (a_failed_tasks_log_opens_at_its_first_failure, engines),
                (a_running_tasks_log_moves_to_its_first_failure, engines),
                (a_long_logs_first_failure_opens_in_sight, engines),
                (a_long_log_follows_its_end_until_scrolled_up, engines),
                (a_short_log_follows_its_end_as_it_outgrows_its_pane, engines),
                (a_log_scrolled_up_stays_there_as_its_tab_hides, engines),
                (a_cancelled_run_says_so, browser),
                (a_playwright_task_opens_at_its_trace, browser),
                (a_cut_short_task_says_cancelled, engines),
                (figures_stand_under_their_headings, browser),
                (pages_load_without_complaints, engines),
            ]
            for test, engine in tests:
                try:
                    test(engine, base)
                    print(f"PASS {test.__name__}")
                except AssertionError as error:
                    failed += 1
                    print(f"FAIL {test.__name__}\n{error}")
            webkit.close()
            scrollbars.close()
            browser.close()
    finally:
        server.shutdown()
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
