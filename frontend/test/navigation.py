#!/usr/bin/env python3
"""Moving between the pages the header's icons open.

- The five icons (Pipelines, Workers, Settings, Users and the account) are one control: the same
  class, the hand cursor, the same cut-corner outline when hovered, white while pressed, and the
  `released` fade once let go.
- Every page the header's icons open is up from the start. Going to the workers, users, settings
  or pipeline page, the first time or again, paints its content before any request goes out, its
  main is never empty or without that content, and no stream opens again: the tab's one stream
  feeds the grid and the workers whichever shows.
- Someone logged in who opens the login page goes on to where they were going, or home, and
  going back after logging in does not land on the form.
- An admin who logs in sees the users at once, on a boss where logged out may only read; until
  then no page asks for them.
- A task page asks for its task alone, and a workers page for no pipeline. Pointing at the
  Pipelines icon loads the grid, which then shows at once.
- A run's results opened cold, then the grid of its pipeline, shows the grid's rows.
- Each of those pages fits a 320px phone without anything scrolling sideways, and its tables span
  a 1280px screen.

Chromium, and WebKit as an iPhone sees it. The boss is shell.py's stand-in, with a logged-in user
(so the account is the menu's button), a worker and a user. Like shell.py, it runs in Playwright's
image (see shell_nav.rs).
"""

import json
import sys
import traceback
from urllib.parse import urlparse

import shell

shell.ME = b'{"name":"iv","role":"admin","logged_in":true}'
shell.WORKERS = shell.part(
    "Workers",
    {
        "now": 10_000,
        "workers": [
            {
                "url": "http://gpu-rig-01:7358",
                "info": {
                    "hostname": "gpu-rig-01",
                    "arch": "x86_64",
                    "version": "0.2.0",
                    "labels": ["x86", "gpu"],
                    "capacity": 4,
                },
                "since": 1_000,
                "problem": None,
                "tasks": [],
            }
        ],
    },
)
USER = {
    "id": 1,
    "name": "alice",
    "role": "write",
    "passwords": 1,
    "certificates": 0,
    "passkeys": 0,
    "tokens": 0,
    "certs": [],
    "keys": [],
}
shell.USERS = json.dumps([USER]).encode()

ICONS = ["Pipelines", "Workers", "Settings", "Users", "Account, iv"]

# Each page: the icon that opens it, where it lands, and what only it shows once it has its data.
PAGES = {
    "workers": ("Workers", "/workers", "table.workers td.url"),
    "users": ("Users", "/users", "table.users td.name"),
    "settings": ("Settings", "/settings", "form.settings input"),
    "pipelines": ("Pipelines", "/pipeline/app", f".grid a[href='/task/{shell.TASK}']"),
}

# Pages left stay in the document, hidden: only what shows counts.
SHOWN = "(s) => [...document.querySelectorAll(s)].find((e) => e.checkVisibility())"

# How an icon looks: everything the hover outline, the cursor and the cut corners are made of.
LOOK = """(icon) => {
    const css = getComputedStyle(icon);
    const before = getComputedStyle(icon, "::before");
    return {
        cursor: css.cursor,
        background: css.backgroundColor,
        color: css.color,
        clip: css.clipPath,
        before: [before.content, before.backgroundColor, before.inset, before.clipPath].join(" "),
        size: [icon.offsetWidth, icon.offsetHeight],
    };
}"""


def icon(page, name):
    return page.locator(f'header .links > [aria-label="{name}"]:visible')


def test_header_icons_are_one_control(browser, base, device):
    context = browser.new_context(**device, color_scheme="dark")
    page = context.new_page()
    try:
        page.goto(base + "/pipeline/app")
        page.wait_for_selector(PAGES["pipelines"][2])
        # Pressed and released, an icon goes nowhere: what it looks like is what is under test.
        page.evaluate(
            "addEventListener('click', (e) => { e.preventDefault(); e.stopPropagation(); }, true)"
        )
        controls = page.locator("header:visible .links > :is(a, button)")
        names = [
            controls.nth(i).get_attribute("aria-label") for i in range(controls.count())
        ]
        assert names == ICONS, names
        failures = []
        classes = {name: icon(page, name).get_attribute("class") for name in ICONS}
        if set(classes.values()) != {"icon"}:
            failures.append(f"not one class: {classes}")
        looks = {}
        for name in ICONS:
            control = icon(page, name)
            box = control.bounding_box()
            middle = (box["x"] + box["width"] / 2, box["y"] + box["height"] / 2)
            page.mouse.move(0, 0)
            resting = control.evaluate(LOOK)
            page.mouse.move(*middle)
            hovered = control.evaluate(LOOK)
            page.mouse.down()
            pressed = control.evaluate(LOOK)
            page.mouse.up()
            released = control.evaluate(
                "(icon) => [icon.classList.contains('released'), getComputedStyle(icon).animationName]"
            )
            looks[name] = (resting, hovered, pressed["background"], released)
            if resting["size"] != [44, 44]:
                failures.append(f"{name}: not 44px square: {resting}")
            if hovered["cursor"] != "pointer":
                failures.append(f"{name}: no hand cursor: {hovered}")
            if hovered["background"] == resting["background"]:
                failures.append(f"{name}: no hover outline: {hovered}")
            if pressed["background"] != "rgb(255, 255, 255)":
                failures.append(f"{name}: not white while pressed: {pressed}")
            if released != [True, "released"]:
                failures.append(f"{name}: no release fade: {released}")
        first = looks[ICONS[0]]
        for name, look in looks.items():
            if look != first:
                failures.append(f"{name} looks unlike {ICONS[0]}:\n  {look}\n  {first}")
        assert not failures, "\n".join(failures)
    finally:
        context.close()


ARM = (
    """([path, selector]) => {
    const shown = %s;
    const ready = () => location.pathname === path && !!shown(selector);
    const seen = (window.__revisit = { requests: [], blank: false, ready: false, started: false });
    const note = (url) => seen.requests.push({ url: String(url), ready: ready() });
    const fetch = window.fetch;
    window.fetch = function (input, init) {
        note(input.url ?? input);
        return fetch.apply(this, arguments);
    };
    const Source = window.EventSource;
    window.EventSource = class extends Source {
        constructor(url, options) {
            note(url);
            super(url, options);
        }
    };
    addEventListener("pointerdown", () => { seen.started = true; }, { capture: true, once: true });
    new MutationObserver(() => {
        if (!seen.started || location.pathname !== path) return;
        if (ready()) seen.ready = true;
        else seen.blank = true;
    }).observe(document.documentElement, { childList: true, subtree: true, attributes: true });
}"""
    % SHOWN
)


def visit(page, name):
    label, path, selector = PAGES[name]
    icon(page, label).click()
    page.wait_for_function(
        f"() => location.pathname === {path!r} && ({SHOWN})({selector!r})"
    )


def test_every_page_shows_before_any_request_the_first_time_too(browser, base, device):
    context = browser.new_context(**device, color_scheme="dark")
    page = context.new_page()
    try:
        page.goto(base + "/pipeline/app")
        page.wait_for_selector(PAGES["pipelines"][2])
        # What the other pages show arrives meanwhile, while nothing else happens.
        page.wait_for_timeout(500)
        failures = []
        # First visits, then the pages again.
        for name in [
            "workers",
            "users",
            "settings",
            "pipelines",
            "users",
            "workers",
            "settings",
        ]:
            _, path, selector = PAGES[name]
            page.evaluate(ARM, [path, selector])
            visit(page, name)
            page.wait_for_timeout(300)
            seen = page.evaluate("window.__revisit")
            if seen["blank"] or not seen["ready"]:
                failures.append(f"{name}: on screen without its content: {seen}")
            early = [r["url"] for r in seen["requests"] if not r["ready"]]
            if early:
                failures.append(
                    f"{name}: asked the boss before painting what it had: {early}"
                )
            streams = [r["url"] for r in seen["requests"] if "/events" in r["url"]]
            if streams:
                failures.append(f"{name}: opened a stream again: {streams}")
            # The icon pressed to leave this page last time stays in it, hidden. It must not fade
            # back from white again now that it shows.
            fading = page.evaluate(
                "() => [...document.querySelectorAll('.released')].filter((e) => e.checkVisibility()).map((e) => e.outerHTML.slice(0, 60))"
            )
            if fading:
                failures.append(
                    f"{name}: fades a button released on an earlier visit: {fading}"
                )
        assert not failures, "\n".join(failures)
    finally:
        context.close()


# Anything on the page that scrolls sideways: the page itself, or a region of it.
SIDEWAYS = """() => [document.scrollingElement, ...document.querySelectorAll('body *')]
    .filter((e) => e.checkVisibility() && e.scrollWidth > e.clientWidth
        && (e === document.scrollingElement || ['auto', 'scroll'].includes(getComputedStyle(e).overflowX)))
    .map((e) => `${e.tagName.toLowerCase()}.${e.className} is ${e.scrollWidth}px in ${e.clientWidth}px`)"""

# How much of main's width each table's rows take (a table made a block is wide, its rows not).
# The run grid is a CSS grid, held to the width by pipeline_page.py.
FILLED = """() => [...document.querySelectorAll('main table:not(.grid)')].filter((t) => t.checkVisibility()).map((t) => {
    const main = getComputedStyle(t.closest('main'));
    const room = t.closest('main').clientWidth - parseFloat(main.paddingLeft) - parseFloat(main.paddingRight);
    const widest = Math.max(...[...t.rows].map((row) => row.getBoundingClientRect().width));
    return [t.className, widest / room];
})"""


def test_pages_fit_and_fill_the_width(browser, base, device):
    """From a phone to a desktop, no page scrolls sideways, any part of it either, and on a wide
    screen the tables span the page rather than float in a corner of it."""
    failures = []
    for width in [320, 390, 1280]:
        context = browser.new_context(
            **{**device, "viewport": {"width": width, "height": 800}}
        )
        page = context.new_page()
        for name, (_, path, selector) in PAGES.items():
            page.goto(base + path)
            page.wait_for_selector(selector)
            failures += [f"{width}px {name}: {s}" for s in page.evaluate(SIDEWAYS)]
            if width > 640:
                failures += [
                    f"{width}px {name}: table.{table} takes {share:.0%} of the width"
                    for table, share in page.evaluate(FILLED)
                    if share < 0.99
                ]
        context.close()
    assert not failures, "\n".join(failures)


def test_logging_out_shows_it(browser, base, device):
    """Log Out, from the menu over the pipeline page, ends on the login page, whose header has the
    way back in. No page shows the account of someone no longer logged in."""
    context = browser.new_context(**device)
    page = context.new_page()
    try:
        page.goto(base + "/pipeline/app")
        page.wait_for_selector(PAGES["pipelines"][2])
        icon(page, "Account, iv").click()
        logged_in = shell.ME
        shell.ME = b'{"name":"logged out","role":"admin","logged_in":false}'
        try:
            page.locator("#account button", has_text="Log Out").click()
            page.wait_for_url("**/login")
            icon(page, "Log In").wait_for()
            assert icon(page, "Account, iv").count() == 0
            # Back on the page left, the header has caught up too.
            icon(page, "Pipelines").click()
            page.wait_for_url("**/pipeline/app")
            icon(page, "Log In").wait_for()
            assert icon(page, "Account, iv").count() == 0
        finally:
            shell.ME = logged_in
    finally:
        context.close()


def test_the_login_page_sends_someone_logged_in_on(browser, base, device):
    """Someone logged in who opens the login page goes on to where they were going, or home, never
    to another host; nor does going back after logging in land on the form again."""
    context = browser.new_context(**device)
    page = context.new_page()
    try:
        for url, lands in [
            ("/login?next=/workers", "/workers"),
            ("/login", "/pipeline/app"),
            ("/login?next=//elsewhere.example/workers", "/pipeline/app"),
            ("/login?next=/login", "/pipeline/app"),
        ]:
            page.goto(base + url)
            page.wait_for_url(base + lands, timeout=10_000)
            page.wait_for_selector("main")
            assert page.locator("form.login").count() == 0, url

        logged_in = shell.ME
        shell.ME = b'{"name":"logged out","role":"admin","logged_in":false}'
        try:
            page.goto(base + "/settings")
            page.wait_for_selector(PAGES["settings"][2])
            page.goto(base + "/login?next=/workers")
            # The app's form, not the document's frame of it.
            page.wait_for_selector("body[data-started] form.login")
            page.fill("input[autocomplete=username]", "iv")
            page.fill("input[autocomplete=current-password]", "correct horse")
            shell.ME = logged_in
            page.click("form.login button.primary")
            page.wait_for_url(base + "/workers", timeout=10_000)
            page.wait_for_selector(PAGES["workers"][2])
            page.go_back()
            page.wait_for_url(base + "/settings", timeout=10_000)
            assert page.locator("form.login").count() == 0

            # A boss that lets nobody in without logging in sends them to log in first, then on.
            shell.ME = b'{"name":"logged out","role":"none","logged_in":false}'
            page.goto(base + "/workers")
            page.wait_for_url(base + "/login?next=/workers", timeout=10_000)
            # The app's form, not the document's frame of it.
            page.wait_for_selector("body[data-started] form.login")
            page.fill("input[autocomplete=username]", "iv")
            page.fill("input[autocomplete=current-password]", "correct horse")
            shell.ME = logged_in
            page.click("form.login button.primary")
            page.wait_for_url(base + "/workers", timeout=10_000)
            page.wait_for_selector(PAGES["workers"][2])
        finally:
            shell.ME = logged_in
    finally:
        context.close()


def test_logging_in_comes_back_to_the_run_it_was_sent(browser, base, device):
    """A link to a run's results, on a boss that lets nobody in without logging in, comes back to
    that run once logged in, not to the grid of its pipeline."""
    context = browser.new_context(**device)
    page = context.new_page()
    logged_in = shell.ME
    try:
        results = f"/pipeline/app?run={shell.RUN}"
        shell.ME = b'{"name":"logged out","role":"none","logged_in":false}'
        page.goto(base + results)
        page.wait_for_url(base + "/login?next=" + results, timeout=10_000)
        page.wait_for_selector("body[data-started] form.login")
        page.fill("input[autocomplete=username]", "iv")
        page.fill("input[autocomplete=current-password]", "correct horse")
        shell.ME = logged_in
        page.click("form.login button.primary")
        page.wait_for_url(base + results, timeout=10_000)
        page.wait_for_selector(".results")
    finally:
        shell.ME = logged_in
        context.close()


def test_an_admin_who_logs_in_sees_the_users(browser, base, device):
    """Logged out may read; an admin logs in from the header's Log In. The users page lists the users
    once they are logged in: kept from before the login, it said "it needs admin access" until a
    reload (the 12/13 verification of #101). Before that, no page asks for the users, which only an
    admin may read."""
    context = browser.new_context(**device)
    page = context.new_page()
    logged_in = shell.ME
    asked = []
    page.on("request", lambda r: urlparse(r.url).path == "/api/users" and asked.append(r.url))
    try:
        shell.ME = b'{"name":"logged out","role":"read","logged_in":false}'
        page.goto(base + "/workers")
        page.wait_for_selector(PAGES["workers"][2])
        icon(page, "Users").hover()
        page.wait_for_timeout(500)
        assert asked == [], f"asked for the users before logging in: {asked}"
        icon(page, "Log In").click()
        page.wait_for_url(base + "/login", timeout=10_000)
        page.wait_for_selector("body[data-started] form.login")
        page.fill("input[autocomplete=username]", "iv")
        page.fill("input[autocomplete=current-password]", "correct horse")
        shell.ME = logged_in
        page.click("form.login button.primary")
        page.wait_for_url(base + "/pipeline/app", timeout=10_000)
        page.wait_for_selector(PAGES["pipelines"][2])
        icon(page, "Users").click()
        page.wait_for_function(f"() => ({SHOWN})({PAGES['users'][2]!r})", timeout=10_000)
    finally:
        shell.ME = logged_in
        context.close()


def test_pages_load_only_what_they_show(browser, base, device):
    """A task page asks the boss for its task alone, and a workers page for no pipeline: the stream
    of every pipeline is by far the most a page loads (#101's verification found every page
    pulling it). Pointed at, the Pipelines icon loads the grid before the click, which then shows
    it without a request."""
    context = browser.new_context(**device)
    page = context.new_page()
    asked = []
    page.on("request", lambda r: "/api/" in r.url and asked.append(r.url.replace(base, "")))
    try:
        page.goto(base + f"/task/{shell.TASK}")
        page.wait_for_selector("pre.log")
        page.wait_for_timeout(500)
        assert asked == [f"/api/task/{shell.TASK}/events"], asked
        icon(page, "Pipelines").hover()
        page.wait_for_timeout(500)
        # The other pages' small reads come along.
        assert sorted(asked[1:]) == ["/api/events?first=app", "/api/settings", "/api/users"], asked
        page.evaluate(ARM, ["/pipeline/app", PAGES["pipelines"][2]])
        visit(page, "pipelines")
        page.wait_for_timeout(300)
        seen = page.evaluate("window.__revisit")
        assert not seen["blank"] and seen["requests"] == [], seen

        # Away from every link, so nothing is pointed at.
        page.mouse.move(page.viewport_size["width"] / 2, page.viewport_size["height"] - 5)
        asked.clear()
        page.goto(base + "/workers")
        page.wait_for_selector(PAGES["workers"][2])
        page.wait_for_timeout(500)
        assert sorted(asked) == ["/api/events", "/api/settings", "/api/users"], asked
    finally:
        context.close()


def test_a_run_s_results_then_its_grid(browser, base, device):
    """A run's results opened cold (a shared link), then the grid of its pipeline, by the Pipelines
    icon or the pipeline's tab: the grid has its rows. It measured nothing while the results
    showed, and once shown had used up its turn to (the 12/13 verification of #101: a header over
    no rows, every time)."""
    from playwright.sync_api import TimeoutError as Timeout

    failures = []
    for way in ["icon", "tab"]:
        context = browser.new_context(**device)
        page = context.new_page()
        try:
            page.goto(base + f"/pipeline/app?run={shell.RUN}")
            page.wait_for_selector(".results")
            # Every pipeline has arrived before the click, so no late snapshot measures the grid.
            page.wait_for_timeout(500)
            if way == "icon":
                icon(page, "Pipelines").click()
            else:
                page.locator("nav.tabs a:visible", has_text="app").click()
            try:
                page.wait_for_function(
                    f"() => location.search === '' && ({SHOWN})({PAGES['pipelines'][2]!r})",
                    timeout=3_000,
                )
            except Timeout:
                failures.append(f"{way}: the grid shows no rows")
        finally:
            context.close()
    assert not failures, "\n".join(failures)


def test_a_refusal_shows_until_a_change_goes_through(browser, base, device):
    """The users page says why the boss refused a change until a later change goes through, whatever
    the change: a refusal left up would read as the later change failing too."""
    context = browser.new_context(**device)
    page = context.new_page()
    users = shell.USERS
    iv = {
        "id": 1,
        "name": "iv",
        "role": "admin",
        "passwords": 1,
        "tokens": 0,
        "certs": [],
        "keys": [],
    }
    shell.USERS = json.dumps([shell.LOGGED_OUT, iv]).encode()
    refusal = "that would leave nobody able to administer this boss"
    try:
        page.goto(base + "/users")
        row = page.locator("table.users tr").filter(
            has=page.locator("td.name", has_text="iv")
        )
        remove = row.locator("button", has_text="Remove")
        shell.REFUSED["/api/remove-user"] = refusal
        remove.click()
        page.locator("pre.notice", has_text=refusal).wait_for(timeout=10_000)
        del shell.REFUSED["/api/remove-user"]
        remove.click()
        page.locator("pre.notice").wait_for(state="detached", timeout=10_000)
    finally:
        shell.REFUSED.clear()
        shell.USERS = users
        context.close()


def main():
    if shell.dist_stale():
        raise SystemExit(
            "frontend/dist is missing or older than frontend/: run ./build.sh (or frontend/build.sh) first"
        )
    server, base = shell.start_server()
    from playwright.sync_api import sync_playwright

    failed = 0
    try:
        with sync_playwright() as playwright:
            chromium = playwright.chromium.launch(
                args=["--no-sandbox", "--disable-dev-shm-usage"]
            )
            webkit = playwright.webkit.launch()
            desktop = {"viewport": {"width": 1280, "height": 800}}
            # An iPhone's screen, but a mouse: hover is what the test is about.
            iphone = {
                "viewport": {"width": 390, "height": 800},
                "user_agent": playwright.devices["iPhone 15"]["user_agent"],
            }
            try:
                tests = [
                    test_header_icons_are_one_control,
                    test_every_page_shows_before_any_request_the_first_time_too,
                    test_pages_fit_and_fill_the_width,
                    test_logging_out_shows_it,
                    test_the_login_page_sends_someone_logged_in_on,
                    test_logging_in_comes_back_to_the_run_it_was_sent,
                    test_a_run_s_results_then_its_grid,
                    test_a_refusal_shows_until_a_change_goes_through,
                    test_an_admin_who_logs_in_sees_the_users,
                    test_pages_load_only_what_they_show,
                ]
                for test in tests:
                    for engine, device in [("chromium", desktop), ("webkit", iphone)]:
                        browser = chromium if engine == "chromium" else webkit
                        try:
                            test(browser, base, device)
                            print(f"PASS {test.__name__} {engine}")
                        except Exception:
                            failed += 1
                            print(f"FAIL {test.__name__} {engine}")
                            traceback.print_exc()
            finally:
                webkit.close()
                chromium.close()
    finally:
        server.shutdown()
    if failed:
        sys.exit(f"{failed} navigation test(s) failed")


if __name__ == "__main__":
    main()
