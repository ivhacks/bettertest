"""Every page on a phone, at 320 and 390px in Chromium and WebKit: each link, button and field takes
a finger, at least 44 by 44px of hit area, and nothing scrolls sideways.

Hit area is what the browser hit-tests, not the element's box: how many whole pixels across and
down, in one unbroken run through the target, a tap lands on it. So padding and pseudo-elements
count, and a neighbour drawn over it does not. A grid cell's column can be a few pixels wide on a
phone (there is no room for more tasks across it without scrolling sideways), so there a row takes
the taps and opens its run, and of the narrow cells only a failed one is a target: 44px tall and
44px across, over its neighbours. A cell in a column 44px or wider is a target of its own (the 12/11
QA found them links only 32px tall), and every cell's link stands the row's full 44px.

The boss is shell.py's stand-in, with pipeline_page.py's pipeline of 41 stages beside shell.py's
one-task pipelines, a worker up and one down, and a user with a certificate and a passkey. Like shell.py, it runs in Playwright's image (see shell_nav.rs).
"""

import json
import sys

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

# For each visible target in `scope`: its hit area, and how wide its grid column is (null outside the
# grid).
HIT_AREAS = """([finger, scope]) => {
    const found = [];
    const targets = document.querySelector(scope).querySelectorAll('a, button, input, select, textarea');
    for (const target of targets) {
        const shown = target.getBoundingClientRect();
        if (!shown.width || !shown.height || getComputedStyle(target).visibility === 'hidden') continue;
        const cell = target.closest('.grid td');
        // The row takes the taps of a cell too narrow to aim at.
        if (cell && getComputedStyle(target).pointerEvents === 'none') continue;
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
            column: cell ? box.width : null,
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


def pages():
    task = shell.TASK
    many = pipeline_page.run_id(3)
    return [
        ("/pipeline/app", ".grid tbody td"),
        ("/pipeline/many_stages", ".grid tbody td"),
        (f"/pipeline/app?run={shell.RUN}", ".results"),
        (f"/pipeline/many_stages?run={many}", ".results"),
        (f"/task/{task}", ".log"),
        ("/workers", "table.workers button"),
        ("/settings", "input"),
        ("/users", "table.users .cert button"),
        ("/login", "input"),
    ]


def too_small(area):
    # A hit area is whole pixels found one at a time; a box of 43.6px gives 43 of them.
    least = FINGER - 1
    across = least if area["column"] is None else min(least, int(area["column"]) - 1)
    if across <= 0:
        # A column under 2px has no pixel of its own: its neighbours' cells take its taps.
        return False
    return area["width"] < across or area["height"] < least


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
                    column = (
                        ""
                        if area["column"] is None
                        else f" in a {area['column']:.1f}px column"
                    )
                    failures.append(
                        f"{where}: {area['target']} takes {area['width']}x{area['height']}px{column}"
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
            for path in ["/pipeline/app", "/pipeline/many_stages"]:
                pipeline_page.settle(page, base + path, ".grid tbody td")
                # The cells shown, one for each stage: how tall each link stands, and its color.
                cells = page.evaluate(
                    "() => [...document.querySelectorAll('.grid tbody .cell a')]"
                    ".filter(a => a.getClientRects().length)"
                    # clientHeight leaves out the borders, the page's color, above and below.
                    ".map(a => [a.getBoundingClientRect().height, a.clientHeight])"
                )
                if not cells:
                    failures.append(f"{name} {width}px {path}: no cells")
                for link, color in cells:
                    if link < FINGER or color < 32:
                        failures.append(
                            f"{name} {width}px {path}: a cell's link is {link}px tall, its color {color}px"
                        )
                        break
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
    if shell.dist_stale():
        raise SystemExit(
            "frontend/dist is missing or older than frontend/: run ./build.sh (or frontend/build.sh) first"
        )
    shell.PIPELINES["many_stages"] = shell.snapshot(pipeline_page.body())
    # Rows, so their buttons are measured too: Forget on each worker, a user's on theirs.
    shell.WORKERS = shell.snapshot(run_page.WORKERS)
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
                    tap_targets_take_a_finger,
                    grid_cells_stand_tall,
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
