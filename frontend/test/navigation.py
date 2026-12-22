#!/usr/bin/env python3
"""Moving between the pages the header's icons open.

- The icons (Pipelines, Workers, Settings, Users, Secrets once logged in, and the account) are one
  control: the same class, the hand cursor, the same cut-corner outline when hovered, white while
  pressed, and the `released` fade once let go.
- Every page the header's icons open is up from the start, whichever page the tab opened on (a
  grid, a run's results, a task, workers, settings or users), for an admin and for a browser
  logged out that may only read. Going to the workers, users, settings or pipeline page, the
  first time or again, in any order, paints its content without any request (none DevTools sees
  either, the favicon and cache hits included), its main is never
  empty or without that content, and no stream opens again: the tab's one stream feeds the grid
  and the workers whichever shows.
- Someone logged in who opens the login page goes on to where they were going, or home, and
  going back after logging in does not land on the form.
- An admin who logs in sees the users at once, on a boss where logged out may only read; until
  then no page asks for them, and the users page says why not without asking. Logging out again
  leaves them behind.
- A page opened cold asks for its own data first, then for every other page's: a task page for
  its task, then the tab's stream and, for an admin, the users. The settings come in the
  document.
- A run's results opened cold, then the grid of its pipeline, shows the grid's rows.
- Opened cold on another page, the tab draws the grid, rows and all, behind it while it is hidden:
  the first switch to it only shows it, as every later one does.
- A press on the frame that the app's start would cut in two (begun on the frame's link, ended on
  the app's) still clicks: the app waits for it to end. A press on a users page button that a
  reload of the users lands in still clicks: the reload rebuilds only the role dropdowns.
- A form whose change the boss refuses keeps what was typed into it; one it takes empties.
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

ICONS = ["Pipelines", "Workers", "Settings", "Users", "Secrets", "Account, iv"]

# Logged out, on a boss where that may only read.
READER = b'{"name":"logged out","role":"read","logged_in":false}'

# Each page: the icon that opens it, where it lands, and what only it shows once it has its data.
PAGES = {
    "workers": ("Workers", "/workers", "table.workers td.worker"),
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


def shows(name):
    """What only page `name` shows once it has its data, for the browser logged in now: below admin,
    the users page says why there are none, with the way to log in."""
    if name == "users" and json.loads(shell.ME)["role"] != "admin":
        return "main a[href='/login?next=/users']"
    return PAGES[name][2]


def visit(page, name):
    label, path, _ = PAGES[name]
    selector = shows(name)
    icon(page, label).click()
    page.wait_for_function(
        f"() => location.pathname === {path!r} && ({SHOWN})({selector!r})"
    )


def test_every_page_shows_before_any_request_the_first_time_too(browser, base, device):
    failures = []
    me = shell.ME
    cold = [
        "/pipeline/app",
        f"/pipeline/app?run={shell.RUN}",
        f"/task/{shell.TASK}",
        "/workers",
        "/settings",
        "/users",
    ]
    try:
        for shell.ME in [me, READER]:
            for start in cold:
                failures += walk(browser, base, device, start)
    finally:
        shell.ME = me
    assert not failures, "\n".join(failures)


# The buttons on screen that fade back from white, as one just released does.
FADING = "() => [...document.querySelectorAll('.released')].filter((e) => e.checkVisibility()).map((e) => e.outerHTML.slice(0, 60))"


def test_going_back_fades_no_button(browser, base, device):
    """Back to a page left by pressing an icon: the icon, there still, does not fade again."""
    context = browser.new_context(**device)
    page = context.new_page()
    try:
        page.goto(base + "/workers")
        page.wait_for_function(f"() => ({SHOWN})({shows('workers')!r})")
        visit(page, "settings")
        page.go_back()
        page.wait_for_function(f"() => location.pathname === '/workers' && ({SHOWN})({shows('workers')!r})")
        fading = page.evaluate(FADING)
        assert not fading, f"fades a button released before going back: {fading}"
    finally:
        context.close()


def walk(browser, base, device, start):
    """Opens `start` cold, then goes round every page twice, Users, Workers, Settings, Pipelines:
    what went wrong."""
    context = browser.new_context(**device, color_scheme="dark")
    page = context.new_page()
    asked = []
    page.on("request", lambda r: asked.append(r.url.replace(base, "")))
    # Everything Chromium asks for, as DevTools sees it: what the browser itself fetches (the
    # favicon, again at each page, live on 12/13), data: urls and cache hits too.
    if browser.browser_type.name == "chromium":
        cdp = context.new_cdp_session(page)
        cdp.send("Network.enable")
        cdp.on("Network.requestWillBeSent", lambda e: asked.append(e["request"]["url"][:80]))
    who = json.loads(shell.ME)["name"]
    failures = []
    try:
        page.goto(base + start)
        # Any match that shows: Playwright's wait_for_selector waits on the first, and kept pages
        # and the shown page's grids of other pipelines, hidden, may already be in front of it.
        content = "pre.log" if "/task/" in start else "main > :not(p.loading)"
        page.wait_for_function(f"() => ({SHOWN})({content!r})")
        # What the other pages show arrives meanwhile, while nothing else happens: every kept
        # page's data, hidden or not, and what the page opened on asks for after its own. Waited
        # for rather than given a fixed time, which a busy machine overran (the 12/16 run).
        kept = [shows(name) for name in PAGES]
        page.wait_for_function("(all) => all.every((s) => document.querySelector(s))", arg=kept)
        expected = ["/api/events?first="]
        if "?run=" in start:
            expected += ["/views", "plotly", "report.html"]
        for _ in range(300):
            if all(any(want in url for url in asked) for want in expected):
                break
            page.wait_for_timeout(50)
        else:
            failures.append(f"{who}, from {start}: never asked for all of {expected}: {asked}")
        page.wait_for_timeout(500)
        asked.clear()
        names = ["users", "workers", "settings", "pipelines"] * 2
        # Each a move to another page: pressing the icon of the page shown fades it, rightly.
        if urlparse(base + start).path == "/users":
            names = names[1:] + names[:1]
        for name in names:
            page.evaluate(ARM, [PAGES[name][1], shows(name)])
            visit(page, name)
            page.wait_for_timeout(200)
            seen = page.evaluate("window.__revisit")
            where = f"{who}, from {start}, {name}"
            if seen["blank"] or not seen["ready"]:
                failures.append(f"{where}: on screen without its content: {seen}")
            # The icon pressed to leave this page last time stays in it, hidden. It must not fade
            # back from white again now that it shows.
            fading = page.evaluate(FADING)
            if fading:
                failures.append(f"{where}: fades a button released on an earlier visit: {fading}")
        if asked:
            failures.append(f"{who}, from {start}: asked the boss going round the pages: {asked}")
    finally:
        context.close()
    return failures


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
    """A link to a stage of a run's results, on a boss that lets nobody in without logging in, comes
    back to that run and that stage once logged in, not to the grid of its pipeline nor the top of
    the results."""
    context = browser.new_context(**device)
    page = context.new_page()
    logged_in = shell.ME
    try:
        results = f"/pipeline/app?run={shell.RUN}#stage-Test"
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
        assert page.evaluate("location.hash") == "#stage-Test"
    finally:
        shell.ME = logged_in
        context.close()


def test_a_restart_starts_once_however_often_it_is_pressed(browser, base, device):
    """A double click on a restart button starts one restart, not two runs: until the boss answers,
    the buttons send nothing more. Once it refuses, they send again."""
    context = browser.new_context(**device)
    page = context.new_page()
    held = []
    page.route("**/api/restart/**", lambda route: held.append(route))
    try:
        page.goto(f"{base}/task/{shell.TASK}")
        run = page.locator("header .restart button", has_text="Run")
        run.dblclick()
        run.click()
        page.wait_for_timeout(500)
        assert len(held) == 1, f"{len(held)} restarts for one press"
        held[0].fulfill(status=409, content_type="text/plain", body="the run is running")
        notice = page.locator("pre.notice").filter(visible=True)
        notice.wait_for()
        assert notice.inner_text() == "could not restart: the run is running", notice.inner_text()
        run.click()
        page.wait_for_timeout(500)
        assert len(held) == 2, f"{len(held)} restarts once the first was refused"
        held[1].abort()
    finally:
        context.close()


def test_a_change_goes_once_however_often_it_is_pressed(browser, base, device):
    """A double click on New Token, Add User, a secret's Remove, Save or a worker's Sweep sends one
    request: until the boss answers, presses send nothing more. Each went once a press, so a second
    token was made and only it shown, a second user or remove was refused as a duplicate, a second
    save said it deleted nothing over what the first deleted, and a second sweep was refused as one
    under way. Once the boss refuses, a press sends again."""
    context = browser.new_context(**device)
    page = context.new_page()
    users, workers = shell.USERS, shell.WORKERS
    iv = {"id": 1, "name": "iv", "role": "admin", "passwords": 1, "tokens": 0, "certs": [], "keys": []}
    shell.USERS = json.dumps([shell.LOGGED_OUT, iv]).encode()
    snapshot = json.loads(workers)["Snapshot"]["Workers"]
    stats = {
        "memory_total": 16_000_000_000,
        "memory_available": 9_400_000_000,
        "disk_total": 500_000_000_000,
        "disk_available": 210_000_000_000,
        "sweep": "idle",
        "swept": None,
    }
    snapshot["workers"] = [{**w, "stats": stats} for w in snapshot["workers"]]
    shell.WORKERS = shell.part("Workers", snapshot)
    notice = page.locator("pre.notice:visible")

    def once(path, url, press):
        held = []
        page.route("**" + url, lambda route: held.append(route))
        page.goto(base + path)
        press(lambda locator: locator.dblclick())
        page.wait_for_timeout(500)
        assert len(held) == 1, f"{path}: {len(held)} requests for one double click"
        held[0].fulfill(status=409, content_type="text/plain", body="the boss said no")
        notice.filter(has_text="the boss said no").wait_for(timeout=10_000)
        press(lambda locator: locator.click())
        page.wait_for_timeout(500)
        assert len(held) == 2, f"{path}: {len(held)} requests once the first was refused"
        held[1].abort()
        page.unroute("**" + url)

    def row(name):
        return page.locator("table.users tr:visible").filter(
            has=page.locator("td.name", has_text=name)
        )

    def add_user(click):
        form = page.locator("main form.add:visible").filter(has=page.locator("select"))
        form.locator("input[type=text]").fill("bob")
        form.locator("input[type=password]").fill("12345678")
        click(form.locator("button", has_text="Add User"))

    try:
        new_token = row("iv").locator("button", has_text="New Token")
        once("/users", "/api/new-token", lambda click: click(new_token))
        once("/users", "/api/add-user", add_user)
        secret = page.locator("main table.secrets button:visible", has_text="Remove").first
        once("/secrets", "/api/remove-secret", lambda click: click(secret))
        save = page.locator("main form.settings button:visible", has_text="Save")
        once("/settings", "/api/settings", lambda click: click(save))
        sweep = page.locator("main button[title=Sweep]:visible").first
        once("/workers", "/api/sweep-worker", lambda click: click(sweep))
    finally:
        shell.USERS, shell.WORKERS = users, workers
        context.close()


def test_saving_the_settings_says_what_it_deleted(browser, base, device):
    """Saving says what the retention it set deleted, and, where it deleted nothing, only that it
    saved: "Deleted the logs of 0 tasks and the artifacts of 0" said nothing a reader needed."""
    context = browser.new_context(**device)
    page = context.new_page()
    try:
        page.goto(base + "/settings")
        save = page.locator("main form.settings button:visible", has_text="Save")
        saved = page.locator("main p.saved:visible")

        def answer(swept):
            return lambda route: route.fulfill(json=swept)

        for swept, said in [
            ({"logs": 0, "artifacts": 0}, "Saved."),
            ({"logs": 3, "artifacts": 1}, "Saved. Deleted the logs of 3 tasks and the artifacts of 1."),
        ]:
            page.route("**/api/settings", answer(swept))
            save.click()
            saved.filter(has_text=said).wait_for(timeout=10_000)
            assert saved.inner_text() == said, saved.inner_text()
            page.unroute("**/api/settings")
    finally:
        context.close()


def test_an_admin_who_logs_in_sees_the_users(browser, base, device):
    """Logged out may read; an admin logs in from the header's Log In. The users page lists the users
    once they are logged in: kept from before the login, it said "it needs admin access" until a
    reload (the 12/13 verification of #101). Before that, no page asks for the users, which only an
    admin may read: the users page says why not as the boss would. Logging out leaves them behind."""
    context = browser.new_context(**device)
    page = context.new_page()
    logged_in = shell.ME
    asked = []
    page.on("request", lambda r: urlparse(r.url).path == "/api/users" and asked.append(r.url))
    try:
        shell.ME = READER
        page.goto(base + "/workers")
        page.wait_for_selector(PAGES["workers"][2])
        visit(page, "users")
        notice = page.locator("pre.notice").filter(visible=True).inner_text()
        assert notice == "log in to do this: it needs admin access", notice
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
        assert len(asked) == 1, asked

        icon(page, "Account, iv").click()
        shell.ME = READER
        page.locator("#account button", has_text="Log Out").click()
        page.wait_for_url("**/login")
        icon(page, "Users").click()
        try:
            page.wait_for_function(f"() => ({SHOWN})({shows('users')!r})", timeout=10_000)
        except Exception as e:
            # What was on screen instead: once (12/16, WebKit, the full suite) this never showed.
            started = page.evaluate("document.body.hasAttribute('data-started')")
            said = page.locator("body").inner_text()[:300]
            raise AssertionError(f"at {page.url}, started {started}, showing {said!r}") from e
        assert page.locator("table.users").count() == 0
        assert len(asked) == 1, f"asked for the users once logged out: {asked}"
    finally:
        shell.ME = logged_in
        context.close()


def test_a_cold_page_loads_every_page_s_data(browser, base, device):
    """A page opened cold asks for its own data first, then for what every other page the header
    opens shows, so going to one is instant: the tab's stream (the workers and every pipeline) and,
    for an admin, the users. The settings come in the document. Opened from a task page, the first
    switch fetched the settings and opened the stream, and the grid loaded all its pipelines on the
    click."""
    me = shell.ME
    try:
        for shell.ME, users in [(me, ["/api/secrets", "/api/users"]), (READER, [])]:
            for start, own in [
                (f"/task/{shell.TASK}", [f"/api/task/{shell.TASK}/events"]),
                ("/workers", []),
            ]:
                context = browser.new_context(**device)
                page = context.new_page()
                asked = []
                page.on(
                    "request",
                    lambda r: "/api/" in r.url and asked.append(r.url.replace(base, "")),
                )
                try:
                    page.goto(base + start)
                    page.wait_for_timeout(1000)
                    rest = sorted(["/api/events?first=app", *users])
                    ok = asked[: len(own)] == own and sorted(asked[len(own) :]) == rest
                    assert ok, (shell.ME, start, asked)
                finally:
                    context.close()
    finally:
        shell.ME = me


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


# Elements the grid's page gains or loses from now on (`window.__grid`).
# Elements of the grid added or taken away from now on: a node that is the grid or a cell, or
# holds one.
GRID_CHANGES = """() => {
    const seen = (window.__grid = { changed: 0 });
    const grid = (n) => n.nodeType === 1 && (n.matches(".grid, .cell") || n.querySelector(".cell"));
    new MutationObserver((records) => {
        for (const r of records) {
            seen.changed += [...r.addedNodes, ...r.removedNodes].filter(grid).length;
        }
    }).observe(document.querySelector(".grid").closest(".page"), { childList: true, subtree: true });
}"""


def test_the_grid_is_drawn_before_it_first_shows(browser, base, device):
    """Opened cold on another page, or on a run's results, the tab draws the grid behind it, rows
    and all, while it is hidden, so the first switch to it only shows it, as every later one does.
    Drawn at the switch, the rows made the first switch twice as slow as the next (26 ms against
    14 on the 12/14 measurements, ~60 under a trace from a task page; 23 against 10 from a run's
    results)."""
    from playwright.sync_api import TimeoutError as Timeout

    failures = []
    starts = [f"/task/{shell.TASK}", "/workers", "/settings", "/users", f"/pipeline/app?run={shell.RUN}"]
    for start in starts:
        context = browser.new_context(**device)
        page = context.new_page()
        try:
            page.goto(base + start)
            try:
                hidden = ":is(.page, main)[hidden] a.cell"
                page.wait_for_selector(hidden, state="attached", timeout=10_000)
            except Timeout:
                failures.append(f"from {start}: the grid behind it has no rows")
                continue
            page.evaluate(GRID_CHANGES)
            visit(page, "pipelines")
            page.wait_for_timeout(200)
            changed = page.evaluate("window.__grid.changed")
            if changed:
                failures.append(f"from {start}: showing the grid added or took away {changed} elements")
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


def test_a_refusal_on_any_page_goes_with_the_next_try(browser, base, device):
    """A refusal stays until the next try on its page: New Run on the grid, New Worker and Forget
    on the workers page, New Token on the users page. Each left the refusal up, and with the next try
    going through it read as that one failing too."""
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
    refusal = "the boss said no"
    notice = page.locator("pre.notice:visible")

    def refused_then_through(path, press):
        shell.REFUSED[path] = refusal
        press()
        notice.filter(has_text=refusal).wait_for(timeout=10_000)
        del shell.REFUSED[path]
        press()
        notice.wait_for(state="detached", timeout=10_000)

    try:
        page.goto(base + "/pipeline/app")
        page.wait_for_selector(".grid .run >> visible=true")
        new_run = page.locator("header button:visible", has_text="New Run")
        refused_then_through("/api/start-run/app", new_run.click)

        page.goto(base + "/workers")
        page.on("dialog", lambda dialog: dialog.accept("http://new-worker:7358"))
        new_worker = page.locator("main button:visible", has_text="New Worker")
        refused_then_through("/api/add-worker", new_worker.click)
        def forget():
            page.locator("main button[title=Forget]:visible").first.click()
            page.locator(".window button.primary", has_text="Forget").click()

        refused_then_through("/api/forget-worker", forget)

        page.goto(base + "/users")
        row = page.locator("table.users tr:visible").filter(
            has=page.locator("td.name", has_text="iv")
        )
        shell.REFUSED["/api/remove-user"] = refusal
        row.locator("button", has_text="Remove").click()
        notice.filter(has_text=refusal).wait_for(timeout=10_000)
        del shell.REFUSED["/api/remove-user"]
        row.locator("button", has_text="New Token").click()
        page.locator(".window pre.token", has_text="Bearer").wait_for(timeout=10_000)
        assert notice.count() == 0, "the refusal stayed up behind the new token"
    finally:
        shell.REFUSED.clear()
        shell.USERS = users
        context.close()


def test_a_short_password_is_refused_before_the_form_empties(browser, base, device):
    """The boss refuses a password under 8 characters. The browser refuses it first, sending
    nothing, so the add form keeps what was typed; the set-password window likewise stays open."""
    context = browser.new_context(**device)
    page = context.new_page()
    posted = []
    page.on("request", lambda r: r.method == "POST" and posted.append(urlparse(r.url).path))
    try:
        page.goto(base + "/users")
        form = page.locator("main form.add:visible").filter(has=page.locator("select"))
        form.locator("input[type=text]").fill("bob")
        form.locator("input[type=password]").fill("1234567")
        form.locator("button", has_text="Add User").click()
        page.wait_for_timeout(500)
        assert posted == [], f"a short password went to the boss: {posted}"
        assert form.locator("input[type=text]").input_value() == "bob"
        assert form.locator("input[type=password]").input_value() == "1234567"

        row = page.locator("table.users tr:visible").filter(
            has=page.locator("td.name", has_text="alice")
        )
        row.locator("button", has_text="Set Password").click()
        window = page.locator(".window")
        window.locator("input[type=password]").fill("1234567")
        window.locator("button", has_text="Set Password").click()
        page.wait_for_timeout(500)
        assert posted == [], f"a short password went to the boss: {posted}"
        assert window.count() == 1, "the window closed on a password the boss refuses"
    finally:
        context.close()


def test_a_refused_change_keeps_what_was_typed(browser, base, device):
    """The add-user and set-secret forms empty once the boss takes what they send. They emptied as
    they sent, so one the boss refused (a name already taken, a session gone) cost what was typed:
    a secret's value pasted from elsewhere, say. Refused, the form keeps it to send again."""
    context = browser.new_context(**device)
    page = context.new_page()
    notice = page.locator("pre.notice:visible")
    try:
        for path, url, button, typed in [
            ("/users", "/api/add-user", "Add User", ("bob", "12345678")),
            ("/secrets", "/api/set-secret", "Set Secret", ("API_KEY", "n3w-value")),
        ]:
            page.goto(base + path)
            form = page.locator("main form.add:visible")
            form.wait_for(timeout=10_000)
            inputs = (form.locator("input[type=text]"), form.locator("input[type=password]"))
            for field, text in zip(inputs, typed):
                field.fill(text)
            shell.REFUSED[url] = "the boss said no"
            form.locator("button", has_text=button).click()
            notice.filter(has_text="the boss said no").wait_for(timeout=10_000)
            kept = tuple(field.input_value() for field in inputs)
            assert kept == typed, f"{path}: refused, the form kept {kept} of {typed}"
            del shell.REFUSED[url]
            form.locator("button", has_text=button).click()
            for _ in range(200):
                if all(field.input_value() == "" for field in inputs):
                    break
                page.wait_for_timeout(50)
            emptied = tuple(field.input_value() for field in inputs)
            assert emptied == ("", ""), f"{path}: taken, the form kept {emptied}"
    finally:
        shell.REFUSED.clear()
        context.close()


def test_someone_logged_in_who_may_read_nothing_is_told_so(browser, base, device):
    """A user whose role is none logs in, and the login page loads again, as for everyone: it sends
    on whoever may read. It sent them nowhere and said nothing, so the form read as a failed login.
    It says why, as the boss would."""
    context = browser.new_context(**device)
    page = context.new_page()
    logged_in = shell.ME
    try:
        shell.ME = b'{"name":"bob","role":"none","logged_in":true}'
        page.goto(base + "/workers")
        page.wait_for_url(base + "/login?next=/workers", timeout=10_000)
        page.wait_for_selector("body[data-started] form.login")
        notice = page.locator("pre.notice:visible")
        notice.wait_for(timeout=10_000)
        assert notice.inner_text() == "bob has none access, and this needs read", notice.inner_text()
    finally:
        shell.ME = logged_in
        context.close()


def test_the_secrets_page_sets_and_removes_by_name(browser, base, device):
    """One form sets a secret, new or not, and empties itself for the next; each row removes its
    secret. The page sends values to the boss and shows none, nor offers another way to set one."""
    context = browser.new_context(**device)
    page = context.new_page()
    posted = []
    page.on(
        "request",
        lambda r: r.method == "POST" and posted.append((r.url.replace(base, ""), r.post_data_json)),
    )
    try:
        page.goto(base + "/secrets")
        # The users page, kept hidden, has a table and a form of the same classes.
        row = page.locator("main table.users tbody tr:visible")
        row.wait_for(timeout=10_000)
        assert row.locator("button").all_inner_texts() == ["Remove"]
        name = page.locator("main form.add:visible input[type=text]")
        value = page.locator("main form.add:visible input[type=password]")
        name.fill("API_KEY")
        value.fill("n3w-value")
        page.locator("main form.add:visible button", has_text="Set Secret").click()
        for _ in range(200):
            if len(posted) == 1 and (name.input_value(), value.input_value()) == ("", ""):
                break
            page.wait_for_timeout(50)
        assert (name.input_value(), value.input_value()) == ("", "")
        row.locator("button", has_text="Remove").click()
        for _ in range(200):
            if len(posted) == 2:
                break
            page.wait_for_timeout(50)
        assert posted == [
            ("/api/set-secret", {"name": "API_KEY", "value": "n3w-value"}),
            ("/api/remove-secret", {"name": "API_KEY"}),
        ], posted
        assert "n3w-value" not in page.content()
    finally:
        context.close()


SECRETS_LAYOUT = """() => {
    const box = (e) => e.getBoundingClientRect();
    const rows = [...document.querySelectorAll('main table.secrets tr')].filter((r) => r.checkVisibility());
    const hint = [...document.querySelectorAll('main p.hint')].find((p) => p.checkVisibility());
    return {
        rows: rows.map((row) => {
            const [name, remove] = [row.querySelector('code'), row.querySelector('button')].map(box);
            return {
                row: box(row).toJSON(), nameLeft: name.left, nameMiddle: (name.top + name.bottom) / 2,
                remove: remove.toJSON(), removeMiddle: (remove.top + remove.bottom) / 2,
            };
        }),
        code: [...hint.querySelectorAll('code')].map((c) => ({
            text: c.textContent, font: getComputedStyle(c).fontFamily, lines: c.getClientRects().length,
        })),
    };
}"""


def test_the_secrets_page_s_rows_end_in_remove_and_its_hint_is_code(browser, base, device):
    """Each secret's Remove ends its row, level with the name, on a wide screen; on a phone it takes
    a finger. A name too long for a phone's line wraps rather than scroll the page sideways. The
    hint's example and the file it names are code, each on one line, as a word is."""
    names = ["API_KEY", "SOUNDCLOUD_CLIENT_SECRET_FOR_THE_PRODUCTION_DEPLOYMENT_IN_EUROPE"]
    failures = []
    for width in [320, 390, 1280]:
        context = browser.new_context(**{**device, "viewport": {"width": width, "height": 800}})
        page = context.new_page()
        page.route("**/api/secrets", lambda route: route.fulfill(json=names))
        try:
            page.goto(base + "/secrets")
            page.locator("main table.secrets tr:visible").nth(1).wait_for(timeout=10_000)
            page.evaluate("document.fonts.ready")
            failures += [f"{width}px: {s}" for s in page.evaluate(SIDEWAYS)]
            layout = page.evaluate(SECRETS_LAYOUT)
            for name, row in zip(names, layout["rows"]):
                where, remove = f"{width}px {name}", row["remove"]
                if width > 640:
                    # The cell's padding and the button's margin past it, as the users' buttons.
                    end = row["row"]["right"] - remove["right"]
                    if not 0 <= end <= 22:
                        failures.append(f"{where}: Remove ends {end}px from the row's end")
                    if abs(row["removeMiddle"] - row["nameMiddle"]) > 1:
                        failures.append(f"{where}: Remove is not level with the name: {row}")
                elif min(remove["width"], remove["height"]) < 44:
                    failures.append(f"{where}: Remove takes {remove['width']}x{remove['height']}px")
                if row["nameLeft"] != row["row"]["left"]:
                    failures.append(f"{where}: the name does not start the row: {row}")
            expected = ['@task(secrets=["NAME"])', "$BETTERTEST_SECRETS"]
            if [c["text"] for c in layout["code"]] != expected:
                failures.append(f"{width}px: the hint's code is {layout['code']}")
            for code in layout["code"]:
                if not code["font"].strip('"').startswith("Martian Mono") or code["lines"] != 1:
                    failures.append(f"{width}px: {code}")
        finally:
            context.close()
    assert not failures, "\n".join(failures)


# The pointer at the middle of what `locator` finds.
def point_at(page, locator):
    box = locator.bounding_box()
    page.mouse.move(box["x"] + box["width"] / 2, box["y"] + box["height"] / 2)


def test_a_press_across_the_app_s_start_still_clicks(browser, base, device):
    """Pressed on the frame's Pipelines icon while the wasm loads, released once it has loaded: the
    app has not replaced the frame meanwhile, so the press is a click and goes where it says. The
    12/14 verification lost such taps in WebKit: begun on the frame's icon and ended on the app's,
    a press makes no click."""
    context = browser.new_context(**device)
    page = context.new_page()
    held = []
    page.route("**/*.wasm", lambda route: held.append(route))
    try:
        page.goto(base + "/login", wait_until="commit")
        frame = icon(page, "Pipelines")
        frame.wait_for()
        while not held:
            page.wait_for_timeout(10)
        point_at(page, frame)
        page.mouse.down()
        page.unroute("**/*.wasm")
        page.wait_for_function("performance.getEntriesByType('resource').some(r => r.name.endsWith('.wasm') && r.responseEnd)")
        # Long enough for the app to have started, had it not waited.
        page.wait_for_timeout(1000)
        assert not page.evaluate("document.body.hasAttribute('data-started')"), "the app started under a press"
        page.mouse.up()
        page.wait_for_url("**/pipeline/app", timeout=10_000)
        page.wait_for_selector("body[data-started]", state="attached")
    finally:
        context.close()


def test_a_press_across_a_reload_of_the_users_still_clicks(browser, base, device):
    """The users page loads the users again after every change, refused or not. A press on Remove
    that the reload lands in still removes: the buttons stay as they were."""
    context = browser.new_context(**device)
    page = context.new_page()
    users = shell.USERS
    iv = {"id": 1, "name": "iv", "role": "admin", "passwords": 1, "tokens": 0, "certs": [], "keys": []}
    shell.USERS = json.dumps([shell.LOGGED_OUT, iv]).encode()
    removes = []
    page.on("request", lambda r: r.url.endswith("/api/remove-user") and removes.append(r))
    held = []
    try:
        page.goto(base + "/users")
        row = page.locator("table.users tr").filter(has=page.locator("td.name", has_text="iv"))
        remove = row.locator("button", has_text="Remove")
        # Loaded, before the reloads are held.
        remove.wait_for()
        shell.REFUSED["/api/remove-user"] = "that would leave nobody able to administer this boss"
        page.route("**/api/users", lambda route: held.append(route))
        remove.click()
        page.locator("pre.notice").wait_for()
        while not held:
            page.wait_for_timeout(10)
        del shell.REFUSED["/api/remove-user"]
        point_at(page, remove)
        page.mouse.down()
        page.unroute("**/api/users")
        page.locator("pre.notice").wait_for()
        page.wait_for_load_state("networkidle")
        page.mouse.up()
        page.locator("pre.notice").wait_for(state="detached", timeout=10_000)
        assert len(removes) == 2, f"{len(removes)} removes sent"
    finally:
        shell.REFUSED.clear()
        shell.USERS = users
        context.close()


def main():
    shell.require_fresh_dist()
    server, base = shell.start_server()
    from playwright.sync_api import sync_playwright

    failed = 0
    try:
        with sync_playwright() as playwright:
            # Chromium itself, not its headless shell, which fetches no favicon.
            chromium = playwright.chromium.launch(
                channel="chromium", args=["--no-sandbox", "--disable-dev-shm-usage"]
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
                    test_going_back_fades_no_button,
                    test_pages_fit_and_fill_the_width,
                    test_logging_out_shows_it,
                    test_the_login_page_sends_someone_logged_in_on,
                    test_logging_in_comes_back_to_the_run_it_was_sent,
                    test_a_restart_starts_once_however_often_it_is_pressed,
                    test_a_change_goes_once_however_often_it_is_pressed,
                    test_saving_the_settings_says_what_it_deleted,
                    test_a_run_s_results_then_its_grid,
                    test_the_grid_is_drawn_before_it_first_shows,
                    test_a_refusal_shows_until_a_change_goes_through,
                    test_a_refusal_on_any_page_goes_with_the_next_try,
                    test_a_short_password_is_refused_before_the_form_empties,
                    test_a_refused_change_keeps_what_was_typed,
                    test_someone_logged_in_who_may_read_nothing_is_told_so,
                    test_the_secrets_page_sets_and_removes_by_name,
                    test_the_secrets_page_s_rows_end_in_remove_and_its_hint_is_code,
                    test_a_press_across_the_app_s_start_still_clicks,
                    test_a_press_across_a_reload_of_the_users_still_clicks,
                    test_an_admin_who_logs_in_sees_the_users,
                    test_a_cold_page_loads_every_page_s_data,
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
