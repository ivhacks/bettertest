"""Every page on a phone, at 320 and 390px in Chromium and WebKit: each link, button and field takes
a finger, at least 44 by 44px of hit area, and nothing scrolls sideways. With a mouse, at 1280px,
each takes the pointer in 24 by 24px at least: a grid cell in a column narrower than that (a stage
of one task, among 41) takes it across its whole column instead, and the row's full 24px.

Hit area is what the browser hit-tests, not the element's box: how many whole pixels across and
down, in one unbroken run through the target, a tap lands on it. So padding and pseudo-elements
count, and a neighbour drawn over it does not. Every grid cell is a target of its own, however
many stages the pipeline has: its link, the color and all, is 44px wide or more and stands the
row's full 44px (the 12/8 QA found cells 8 to 12px wide, the 12/11 QA links only 32px tall, the
12/12 QA 39px wide at 320px). Where the stages do not fit across, a finger each, the grid drops
their names and shows one cell a run, the run's worst task's color, which opens its results: the
12/12 verification of #94 found 41 stages wrapping onto nine lines a run, under 1,330px of names.

The boss is shell.py's stand-in, with pipeline_page.py's pipeline of 41 stages and run_page.py's
of five (bettertest's own, as the 12/12 QA met it on /) beside shell.py's one-task pipelines, a
worker up and one down, and a user with a certificate and a passkey. Like shell.py, it runs in
Playwright's image (see shell_nav.rs).
"""

import json
import sys

import disabled_task
import pipeline_page
import run_page
import shell

WIDTHS = [320, 390]
FINGER = 44
USER = {
    "id": 1,
    "name": "alice",
    "role": "write",
    "passwords": 1,
    "tokens": 2,
    "certs": [{"id": 7, "label": "alice-1", "expires": "2028-12-07"}],
    "keys": [{"id": 8, "label": "YubiKey 5"}],
}

# For each visible target in `scope`: its hit area.
HIT_AREAS = """([finger, scope]) => {
    const found = [];
    const targets = document.querySelector(scope).querySelectorAll('a, button, input, select, textarea');
    for (const target of targets) {
        const shown = target.getBoundingClientRect();
        if (!shown.width || !shown.height || !target.checkVisibility({visibilityProperty: true})) continue;
        const cell = target.closest('.grid .cell');
        let box = (cell || target).getBoundingClientRect();
        // main scrolls under the header and above the tabs.
        const view = target.closest('main')?.getBoundingClientRect() ?? {top: 0, bottom: innerHeight};
        if (box.top < view.top + finger || box.bottom > view.bottom - finger) {
            target.scrollIntoView({block: 'center'});
            box = (cell || target).getBoundingClientRect();
        }
        const lands = (x, y) => target.contains(document.elementFromPoint(x, y));
        // The unbroken run of whole pixels, along a line through the box, where a tap lands on it:
        // how many, and the one in the middle.
        const along = (from, to, at) => {
            let first = Math.floor(from);
            while (first <= to && !at(first)) first++;
            if (first > to) return [0, null];
            let [low, high] = [first, first];
            while (high - first < 2 * finger && at(high + 1)) high++;
            while (first - low < 2 * finger && at(low - 1)) low--;
            return [high - low + 1, Math.floor((low + high) / 2)];
        };
        const y = Math.round(box.top + box.height / 2);
        const [width, x] = along(box.left, box.right, x => lands(x, y));
        const [height] = x === null ? [0] : along(box.top, box.bottom, y => lands(x, y));
        found.push({
            target: target.outerHTML.slice(0, 80),
            width,
            height,
            // A grid cell's column, which may be narrower than any target ought to be.
            column: cell || target.closest('.grid') ? Math.floor(box.width) : null,
        });
    }
    return found;
}"""


# The page, or anything on it that scrolls, is wider than the screen. (Plotly parks a measuring svg
# far off the left edge, which pipeline_page.py's stricter check, for pages without views, would
# count.)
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


GRIDS = ["/", "/pipeline/app", "/pipeline/selftest", "/pipeline/many_stages"]


def pages():
    task = shell.TASK
    many = pipeline_page.run_id(3)
    return [(path, ".grid .run a") for path in GRIDS] + [
        (f"/pipeline/app?run={shell.RUN}", ".results"),
        (f"/pipeline/selftest?run={run_page.UNDER_WAY}", ".results"),
        (f"/pipeline/many_stages?run={many}", ".results"),
        (f"/task/{task}", ".log"),
        (f"/task/{disabled_task.OFF}", "button.play"),
        ("/workers", "table.workers button"),
        ("/settings", "input"),
        ("/users", "table.users .cert button"),
        ("/login", "input"),
    ]


def too_small(area):
    # A hit area is whole pixels found one at a time; a box of 43.6px gives 43 of them.
    return min(area["width"], area["height"]) < FINGER - 1


# The least hit area a mouse's pointer needs, across and down.
POINTER = 24


def pointer_too_small(area):
    # A grid cell narrower than a pointer's target takes it across all of its column.
    across = POINTER if area["column"] is None else min(POINTER, area["column"])
    return area["width"] < across - 1 or area["height"] < POINTER - 1


def targets_take_a_pointer(browsers, base):
    """With a mouse, at 1280px in Chromium and WebKit, every link, button and field of every page
    takes the pointer in 24 by 24px or more."""
    failures = []
    for name, browser in browsers:
        context = browser.new_context(viewport={"width": 1280, "height": 800})
        page = context.new_page()
        for path, ready in pages():
            pipeline_page.settle(page, base + path, ready)
            where = f"{name} 1280px {path}"
            areas = page.evaluate(HIT_AREAS, [POINTER, "body"])
            if not areas:
                failures.append(f"{where}: no targets")
            for area in filter(pointer_too_small, areas):
                failures.append(
                    f"{where}: {area['target']} takes {area['width']}x{area['height']}px"
                )
        context.close()
    assert not failures, "\n".join(failures)


def tap_targets_take_a_finger(browsers, base):
    failures = []
    for name, browser in browsers:
        for width in WIDTHS:
            context = browser.new_context(
                viewport={"width": width, "height": 800}, is_mobile=True, has_touch=True
            )
            page = context.new_page()
            for path, ready in pages():
                pipeline_page.settle(page, base + path, ready)
                where = f"{name} {width}px {path}"
                failures += [f"{where}: {p}" for p in page.evaluate(SIDEWAYS)]
                areas = page.evaluate(HIT_AREAS, [FINGER, "body"])
                if not areas:
                    failures.append(f"{where}: no targets")
                for area in filter(too_small, areas):
                    failures.append(
                        f"{where}: {area['target']} takes {area['width']}x{area['height']}px"
                    )
            context.close()
    assert not failures, "\n".join(failures)


def grid_cells_stand_tall(browsers, base):
    failures = []
    for name, browser in browsers:
        for width in WIDTHS:
            context = browser.new_context(
                viewport={"width": width, "height": 800}, is_mobile=True, has_touch=True
            )
            page = context.new_page()
            for path in GRIDS:
                pipeline_page.settle(page, base + path, ".grid .run a")
                # The cells shown, one for each stage or for the run: how wide and tall each link
                # stands, and its color.
                cells = page.evaluate(
                    "() => [...document.querySelectorAll('.grid a.cell')]"
                    ".filter(a => a.getClientRects().length)"
                    # clientHeight leaves out the borders, the page's color, above and below.
                    ".map(a => [a.getBoundingClientRect().width, a.getBoundingClientRect().height, a.clientHeight])"
                )
                if not cells:
                    failures.append(f"{name} {width}px {path}: no cells")
                for across, link, color in cells:
                    if across < FINGER or link < FINGER or color < 32:
                        failures.append(
                            f"{name} {width}px {path}: a cell's link is {across:.1f}x{link}px, its color {color}px tall"
                        )
                        break
            context.close()
    assert not failures, "\n".join(failures)


# The grid as shown: whether any stage names show, and each row's run id and the cells shown, with
# what they link, their states, the boxes of their links (each row's failed tasks' names too), and
# the state of the run's worst task, failed first. Then anything in the grid cut off or ellipsized.
LAYOUT = """() => {
    const shown = e => e.getClientRects().length > 0;
    const box = e => { const r = e.getBoundingClientRect(); return [r.left, r.top, r.right, r.bottom]; };
    const order = ['fail', 'running', 'pending', 'skipped', 'pass'];
    const grid = document.querySelector('.grid');
    const rows = [...grid.querySelectorAll(':scope > :not(.head, style)')].map(tr => {
        const id = tr.querySelector('.run a');
        const states = [...tr.querySelectorAll(':not(.whole) > .cell')]
            .map(c => order.findIndex(s => c.classList.contains(s))).filter(i => i >= 0);
        const cells = [...tr.querySelectorAll('.cell')].filter(shown).map(c => ({
            whole: c.matches('.whole > *'),
            href: c.getAttribute('href'),
            state: order.find(s => c.classList.contains(s)) ?? null,
            box: box(c),
        }));
        const failed = [...tr.querySelectorAll('.failed')].filter(shown).map(box);
        return {run: id.textContent, href: id.getAttribute('href'), id: box(id), cells, failed,
                worst: states.length ? order[Math.min(...states)] : null};
    });
    const cut = [...grid.querySelectorAll('*')].filter(e => shown(e) && (
        getComputedStyle(e).textOverflow === 'ellipsis' || e.textContent.includes('\u2026') ||
        (getComputedStyle(e).overflowX !== 'visible' && e.scrollWidth > e.clientWidth + 1)))
        .map(e => e.outerHTML.slice(0, 80));
    return {names: [...grid.querySelectorAll('.head > *')].filter(shown).length,
            right: grid.getBoundingClientRect().right, rows, cut};
}"""


def apart(a, b):
    """Whether two boxes, [left, top, right, bottom], do not overlap (touching is apart)."""
    return a[2] <= b[0] + 0.5 or b[2] <= a[0] + 0.5 or a[3] <= b[1] + 0.5 or b[3] <= a[1] + 0.5


def stages_fit_or_give_way(browsers, base):
    """At 320 and 390px, in Chromium and WebKit: the 41 stages do not fit across, so the grid shows
    no stage names and each run is one cell, the row's width past its id, 44px tall or more, in the
    color of the run's worst task, linking its results. bettertest's own five stages fit: a cell
    each, 44px square or more, under their names. Nothing overlaps, nothing is cut off."""
    failures = []
    for name, browser in browsers:
        for width in WIDTHS:
            context = browser.new_context(
                viewport={"width": width, "height": 800}, is_mobile=True, has_touch=True
            )
            page = context.new_page()
            for path, stages in [("/pipeline/many_stages", 41), ("/pipeline/selftest", 5)]:
                pipeline_page.settle(page, base + path, ".grid .run a")
                where = f"{name} {width}px {path}"
                grid = page.evaluate(LAYOUT)
                whole = stages == 41
                failures += [f"{where}: {p}" for p in page.evaluate(SIDEWAYS)]
                failures += [f"{where}: {e} is cut off" for e in grid["cut"]]
                if not grid["rows"]:
                    failures.append(f"{where}: no rows")
                if (grid["names"] == 0) != whole:
                    failures.append(f"{where}: {grid['names']} stage names show")
                boxes = []
                for row in grid["rows"]:
                    run = f"{where} run {row['run']}"
                    cells = row["cells"]
                    boxes += [row["id"], *row["failed"], *(c["box"] for c in cells)]
                    if [c["whole"] for c in cells] != ([True] if whole else [False] * stages):
                        failures.append(
                            f"{run}: shows {len(cells)} cells, {sum(c['whole'] for c in cells)} for the run"
                        )
                        continue
                    for cell in cells:
                        left, top, right, bottom = cell["box"]
                        if min(right - left, bottom - top) < FINGER:
                            failures.append(f"{run}: a cell is {right - left:.1f}x{bottom - top:.1f}px")
                    if whole:
                        (cell,) = cells
                        if cell["href"] != row["href"]:
                            failures.append(f"{run}: its cell opens {cell['href']}")
                        if cell["state"] != row["worst"]:
                            failures.append(f"{run}: its cell is {cell['state']}, its worst task {row['worst']}")
                        # From just past the run's id to the grid's right edge.
                        if cell["box"][0] - row["id"][2] > 12 or grid["right"] - cell["box"][2] > 0.5:
                            failures.append(f"{run}: its cell spans {cell['box']}, the id ends at {row['id'][2]}")
                if whole and {r["worst"] for r in grid["rows"]} != {"fail", "running", "pass"}:
                    failures.append(f"{where}: the runs are {[r['worst'] for r in grid['rows']]}, so this checks little")
                overlaps = [
                    (a, b) for i, a in enumerate(boxes) for b in boxes[i + 1 :] if not apart(a, b)
                ]
                if overlaps:
                    failures.append(f"{where}: {overlaps[0][0]} overlaps {overlaps[0][1]}")
            context.close()
    assert not failures, "\n".join(failures)


# What the boss hands over once, as /api/new-token and /api/new-certificate answer.
TOKEN = {"token": "t0k3n"}
CERTIFICATE = {"label": "alice 2", "p12": "UDEy", "password": "pa55word"}


def window_too_small(page, where):
    """What in the window open on the page a finger cannot hit: every link, button and field."""
    areas = page.evaluate(HIT_AREAS, [FINGER, ".window"])
    return [
        f"{where}: {a['target']} takes {a['width']}x{a['height']}px"
        for a in filter(too_small, areas)
    ] or ([] if areas else [f"{where}: no window"])


def secrets_show_once(browsers, base):
    """New Token and New Certificate each open a window with the secret, shown this once, whose
    every link and button takes a finger too; Done closes it."""
    failures = []
    for name, browser in browsers:
        for width in WIDTHS:
            context = browser.new_context(
                viewport={"width": width, "height": 800}, is_mobile=True, has_touch=True
            )
            page = context.new_page()
            for api, answer in [("new-token", TOKEN), ("new-certificate", CERTIFICATE)]:
                page.route(
                    f"**/api/{api}",
                    lambda route, _request, answer=answer: route.fulfill(json=answer),
                )
            pipeline_page.settle(page, base + "/users", "table.users .cert button")
            where = f"{name} {width}px"
            expected = [
                (
                    "New Token",
                    "A token for alice",
                    "Shown this once: copy it now. Scripts and curl send it as",
                    "Authorization: Bearer t0k3n",
                ),
                (
                    "New Certificate",
                    "Certificate alice 2",
                    "Download alice 2.p12, then import it into the browser (Settings,"
                    " Certificates, Import) with this password. Both are shown this once.",
                    "pa55word",
                ),
            ]
            for button, title, about, secret in expected:
                page.get_by_role("button", name=button).click()
                window = page.locator(".window")
                window.wait_for()
                shown = (
                    window.locator("h2").inner_text(),
                    window.locator("p").inner_text(),
                    window.locator("pre.token").inner_text(),
                )
                if shown != (title, about, secret):
                    failures.append(f"{where} {button}: shows {shown}")
                if button == "New Certificate":
                    link = window.locator("a")
                    got = (link.get_attribute("href"), link.get_attribute("download"))
                    if got != ("data:application/x-pkcs12;base64,UDEy", "alice 2.p12"):
                        failures.append(f"{where}: the download is {got}")
                failures += window_too_small(page, f"{where} {button}")
                page.get_by_role("button", name="Done").click()
                if page.locator(".window").count():
                    failures.append(f"{where} {button}: Done left the window open")
            context.close()
    assert not failures, "\n".join(failures)


def windows_take_a_finger(browsers, base):
    """The other windows: a user's password, forgetting a worker."""
    failures = []
    for name, browser in browsers:
        for width in WIDTHS:
            context = browser.new_context(
                viewport={"width": width, "height": 800}, is_mobile=True, has_touch=True
            )
            page = context.new_page()
            where = f"{name} {width}px"
            pipeline_page.settle(page, base + "/users", "table.users .cert button")
            page.get_by_role("button", name="Set Password").first.click()
            failures += window_too_small(page, f"{where} Set Password")
            pipeline_page.settle(page, base + "/workers", "table.workers button")
            page.get_by_role("button", name="Forget").first.click()
            failures += window_too_small(page, f"{where} Forget")
            context.close()
    assert not failures, "\n".join(failures)


def main():
    shell.require_fresh_dist()
    shell.PIPELINES["many_stages"] = shell.part("Pipeline", pipeline_page.body())
    shell.PIPELINES["selftest"] = shell.part("Pipeline", run_page.body())
    shell.TASKS[disabled_task.OFF] = shell.snapshot(disabled_task.skipped_off())
    # Rows, so their buttons are measured too: Forget on each worker, a user's on theirs.
    shell.WORKERS = shell.part("Workers", run_page.WORKERS)
    shell.USERS = json.dumps([shell.LOGGED_OUT, USER]).encode()
    server, base = shell.start_server()
    from playwright.sync_api import sync_playwright

    try:
        with sync_playwright() as playwright:
            chromium = playwright.chromium.launch(
                args=["--no-sandbox", "--disable-dev-shm-usage"]
            )
            webkit = playwright.webkit.launch()
            browsers = [("chromium", chromium), ("webkit", webkit)]
            failed = False
            try:
                tests = (
                    targets_take_a_pointer,
                    tap_targets_take_a_finger,
                    grid_cells_stand_tall,
                    stages_fit_or_give_way,
                    secrets_show_once,
                    windows_take_a_finger,
                )
                for test in tests:
                    try:
                        test(browsers, base)
                        print(f"PASS {test.__name__}")
                    except AssertionError as error:
                        print(f"FAIL {test.__name__}\n{error}")
                        failed = True
            finally:
                webkit.close()
                chromium.close()
    finally:
        server.shutdown()
    if failed:
        sys.exit(1)


if __name__ == "__main__":
    main()
