"""A pipeline shaped like bettertest's own (five stages of 4 to 10 tasks, a long branch name, three
timing charts) in Chromium, at 320 and 390px with no touch screen, and at 1280:

- the grid's cells take a 44px tall tap at a phone's width whatever pointer the browser reports;
- tilted stage names rise from where their stage starts, a line and a margin apart across;
- a run's path in the header takes at most two lines on a phone, and no line of it starts with a
  separator;
- a chart's category labels sit at least LABELS_APART px apart on a phone, and all of them show at
  1280;
- every task's row of the results lays out alike: its outcome, stage and name on one line, how long
  it took below;
- views leave no gap: each row of them fills the width, a lone view included.

The boss is shell.py's stand-in with this pipeline and its views. Like shell.py, it runs in
Playwright's image (see shell_nav.rs, which runs it in cargo test).
"""

import json
import sys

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
PHONES = [320, 390]
FINGER = 44
LABELS_APART = 30


def body():
    spec = {
        "worker": None,
        "labels": ["x86"],
        "image": None,
        "vm": None,
        "arch": None,
        "timeout": None,
        "sandbox": None,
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
                            "worker": "http://worker:7358",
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
    return {
        "name": "selftest",
        "pipelines": ["selftest", "app"],
        "pipeline": {"Ok": {"stages": stages, "sandboxes": {}}},
        "runs": runs,
    }


def timing_chart(name, wide, labels):
    """As .bettertest/bettertest.py's views draw the speed checks' timings."""
    figure = {
        "data": [
            {
                "type": "bar",
                "x": labels,
                "y": [100 + 7 * i for i in range(len(labels))],
                "text": [f"{100 + 7 * i} ms" for i in range(len(labels))],
                "textposition": "outside",
            }
        ],
        "layout": {"yaxis": {"ticksuffix": " ms", "rangemode": "tozero"}},
    }
    return {"name": name, "wide": wide, "figure": figure}


PAGES = ["pipeline", "task", "workers", "settings", "users"]
VIEWS = [
    timing_chart(
        "cold_load_ms",
        True,
        [f"cold {how} {page}" for page in PAGES for how in ("first paint", "loaded")],
    ),
    timing_chart("tab_switch_ms", False, ["tab switch"]),
    timing_chart(
        "navigation_ms",
        True,
        [f"{how} {page}" for page in PAGES[1:] for how in ("navigate to", "back from")],
    ),
]


def settle(page, url, ready):
    page.goto(url)
    page.wait_for_selector(ready, state="attached")
    page.evaluate("document.fonts.ready")
    # The grid measures its names after rendering, then renders again; plotly draws a frame later.
    page.wait_for_timeout(500)


# Each cell's link: how many whole pixels down the middle of its column a tap lands on it.
CELL_HEIGHTS = """() => [...document.querySelectorAll('.grid tbody td.cell a')].map(a => {
    const box = a.closest('td').getBoundingClientRect();
    const x = box.left + box.width / 2;
    let n = 0;
    for (let y = Math.floor(box.top) - 30; y < box.bottom + 30; y++) {
        if (a.contains(document.elementFromPoint(x, y))) n++;
    }
    return n;
})"""


def cells_take_a_finger_at_a_phones_width(browser, base):
    failures = []
    for width in PHONES:
        page = browser.new_page(viewport={"width": width, "height": 800})
        settle(page, f"{base}/pipeline/selftest", ".grid tbody td.cell a")
        heights = page.evaluate(CELL_HEIGHTS)
        short = [h for h in heights if h < FINGER - 1]
        if not heights or short:
            failures.append(
                f"{width}px: of {len(heights)} cells, {len(short)} take a tap under 44px tall: {short[:5]}"
            )
        page.close()
    assert not failures, "\n".join(failures)


# Each tilted stage name: how far its own left edge is from its stage's, before the rotation, and
# how far apart it and the next one are across their slope, against its line.
STAGE_NAMES = """() => [...document.querySelectorAll('.grid th.stage')].map((stage, i, all) => {
    const name = stage.querySelector('span');
    const angle = Math.asin(-new DOMMatrix(getComputedStyle(name).transform).b);
    const next = all[i + 1];
    const across = next && (next.getBoundingClientRect().left - stage.getBoundingClientRect().left) * Math.sin(angle);
    return {name: name.textContent, offset: name.offsetLeft, angle: angle * 180 / Math.PI, across, line: name.offsetHeight};
})"""


def stage_names_rise_from_their_stage(browser, base):
    failures = []
    for width in PHONES:
        page = browser.new_page(viewport={"width": width, "height": 800})
        settle(page, f"{base}/pipeline/selftest", ".grid tbody td.cell a")
        names = page.evaluate(STAGE_NAMES)
        for name in names:
            where = f"{width}px {name['name']}"
            if not name["angle"] > 0:
                failures.append(f"{where}: lies flat, so this checks nothing")
            if name["offset"] != 0:
                failures.append(
                    f"{where}: rises {name['offset']}px from where its stage starts"
                )
            if name["across"] is not None and name["across"] < name["line"] + 8 - 0.5:
                failures.append(
                    f"{where}: {name['across']:.1f}px from the next across, its line is {name['line']}px"
                )
        page.close()
    assert not failures, "\n".join(failures)


# The header's path and buttons: each child's line (by its middle), what it shows before it, and
# where the context starts across.
HEADER = """() => {
    const context = document.querySelector('header .context');
    const left = context.getBoundingClientRect().left;
    const children = [...context.children].flatMap(c => c.classList.contains('actions') ? [...c.children] : [c]);
    return {
        height: document.querySelector('header').getBoundingClientRect().height,
        items: children.map(c => {
            const box = c.getBoundingClientRect();
            return {text: c.textContent, middle: box.top + box.height / 2, left: box.left - left,
                    before: getComputedStyle(c, '::before').content};
        }),
    };
}"""


def lines(middles):
    found = []
    for middle in sorted(middles):
        if not found or middle - found[-1] > 12:
            found.append(middle)
    return found


def run_path_takes_two_lines(browser, base):
    failures = []
    for width in PHONES:
        for touch in (False, True):
            context = browser.new_context(
                viewport={"width": width, "height": 800},
                is_mobile=touch,
                has_touch=touch,
            )
            page = context.new_page()
            settle(page, f"{base}/pipeline/selftest?run={RUN}", ".results")
            header = page.evaluate(HEADER)
            where = f"{width}px{' touch' if touch else ''}"
            taken = lines([item["middle"] for item in header["items"]])
            if len(taken) > 2:
                failures.append(
                    f"{where}: the path takes {len(taken)} lines: {header['items']}"
                )
            for item in header["items"]:
                if item["before"] not in ("none", "normal"):
                    failures.append(
                        f"{where}: {item['text']!r} starts with {item['before']}"
                    )
            # The icons' row, then two lines of 44px buttons, 10px apart, over a 1px border.
            if header["height"] > 10 + 3 * (FINGER + 10) + 1:
                failures.append(f"{where}: the header is {header['height']}px tall")
            context.close()
    assert not failures, "\n".join(failures)


# Each chart's x axis: its category labels' boxes, left to right.
CHART_LABELS = """() => [...document.querySelectorAll('.view')].map(view => ({
    name: view.querySelector('figcaption').textContent,
    boxes: [...view.querySelectorAll('.xtick text')].map(t => t.getBoundingClientRect())
        .map(({left, right, top, bottom}) => ({left, right, top, bottom}))
        .sort((a, b) => a.left - b.left),
}))"""


def chart_labels_keep_apart(browser, base):
    failures = []
    for width in PHONES + [1280]:
        page = browser.new_page(viewport={"width": width, "height": 800})
        settle(page, f"{base}/pipeline/selftest?run={RUN}", ".view .xtick")
        for chart, view in zip(page.evaluate(CHART_LABELS), VIEWS):
            where = f"{width}px {chart['name']}"
            boxes = chart["boxes"]
            categories = len(view["figure"]["data"][0]["x"])
            if not boxes:
                failures.append(f"{where}: no labels")
            pairs = list(zip(boxes, boxes[1:]))
            gaps = [b["left"] - a["left"] for a, b in pairs]
            if width in PHONES and gaps and min(gaps) < LABELS_APART:
                failures.append(f"{where}: labels {min(gaps):.0f}px apart")
            # Slanted, a long label's box reaches over its neighbour's.
            if any(a["right"] > b["left"] and a["bottom"] > b["top"] for a, b in pairs):
                failures.append(f"{where}: labels run into each other: {boxes}")
            if width == 1280 and len(boxes) != categories:
                failures.append(f"{where}: {len(boxes)} labels for {categories} bars")
        page.close()
    assert not failures, "\n".join(failures)


# Each results row: where its name and how long it took are, against the row.
ROWS = """() => [...document.querySelectorAll('.results tbody tr')].map(row => {
    const at = e => e.getBoundingClientRect();
    const name = at(row.querySelector('a'));
    const took = at(row.querySelector('td[data-label="took"]'));
    return {text: row.innerText.replace(/\\s+/g, ' '), nameBottom: name.bottom, tookTop: took.top,
            tookLeft: took.left - at(row).left};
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


def main():
    if shell.dist_stale():
        raise SystemExit(
            "frontend/dist is missing or older than frontend/: run ./build.sh (or frontend/build.sh) first"
        )
    shell.PIPELINES["selftest"] = shell.snapshot(body())
    shell.RUN = RUN
    shell.VIEWS = json.dumps(VIEWS).encode()
    server, base = shell.start_server()
    from playwright.sync_api import sync_playwright

    failed = 0
    try:
        with sync_playwright() as playwright:
            browser = playwright.chromium.launch(
                args=["--no-sandbox", "--disable-dev-shm-usage"]
            )
            tests = [
                cells_take_a_finger_at_a_phones_width,
                stage_names_rise_from_their_stage,
                run_path_takes_two_lines,
                chart_labels_keep_apart,
                task_rows_lay_out_alike,
                views_leave_no_gap,
            ]
            for test in tests:
                try:
                    test(browser, base)
                    print(f"PASS {test.__name__}")
                except AssertionError as error:
                    failed += 1
                    print(f"FAIL {test.__name__}\n{error}")
            browser.close()
    finally:
        server.shutdown()
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
