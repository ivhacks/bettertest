#!/usr/bin/env python3
"""The first burst paints the shell, against the real boss (issue #6).

On a cold load the wasm, the JS that starts it and the fonts are held back, so none of them has
arrived. The page must still have painted its header and navigation, and its text must be
visible: a screenshot has the text's color where each piece of text is, so text the browser hides
while a font loads (font-display: block) counts as not painted. At a desktop width and a phone's,
dark and light, on the homepage and on a task's page.

What paints it must fit the first burst: the document and every response that blocks rendering,
their headers and their compressed bodies as the boss sends them, at most 10 x 1460 = 14600
bytes. Each is fetched again from the boss on a socket with the browser's own request headers,
and every byte of the response is counted.

Chromium only: Playwright's screenshots wait for the fonts, which never come here, so the
screenshot is the DevTools protocol's, which WebKit lacks.

    python3 frontend/test/first_paint.py http://127.0.0.1:7357
"""

import json
import socket
import sys
import time
import urllib.request
from urllib.parse import urlparse

from playwright.sync_api import TimeoutError, sync_playwright

FIRST_BURST = 10 * 1460
VIEWPORTS = {
    "desktop": {"viewport": {"width": 1280, "height": 800}},
    "phone": {
        "viewport": {"width": 390, "height": 844},
        "is_mobile": True,
        "has_touch": True,
    },
}
SCHEMES = ("dark", "light")
# What the app, its start and the fonts are. Anything else the page asks for is let through.
HELD = (".wasm", ".js", ".woff2")
# How near a pixel's color must be to the text's to be the text, out of 255 a channel. Glyphs are
# antialiased at their edges, not at their middles.
NEAR = 40
# Pixels of that color a piece of text needs before it counts as painted: a few glyph strokes.
INKED = 8

# Every piece of text and every icon in the header and the page, where it is and its color.
VISIBLE = """() => {
    const found = [];
    const add = (what, rect, element) => {
        if (rect.width < 1 || rect.height < 1) return;
        found.push({
            what,
            rect: [rect.x, rect.y, rect.width, rect.height],
            color: getComputedStyle(element).color,
        });
    };
    for (const root of document.querySelectorAll("header, main")) {
        const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
        while (walker.nextNode()) {
            const node = walker.currentNode;
            const text = node.textContent.trim();
            if (!text || !node.parentElement.checkVisibility()) continue;
            const range = document.createRange();
            range.selectNodeContents(node);
            add(text, range.getBoundingClientRect(), node.parentElement);
        }
        for (const icon of root.querySelectorAll("svg")) {
            if (icon.checkVisibility()) add(icon.closest("[title]")?.title ?? "icon", icon.getBoundingClientRect(), icon);
        }
    }
    return found;
}"""

# How many pixels in each box are near the color given for it, in the PNG given.
INK = """async ({png, boxes, near}) => {
    const image = new Image();
    image.src = "data:image/png;base64," + png;
    await image.decode();
    const canvas = document.createElement("canvas");
    canvas.width = image.width;
    canvas.height = image.height;
    const context = canvas.getContext("2d");
    context.drawImage(image, 0, 0);
    return boxes.map(({rect, color}) => {
        const [r, g, b] = color.match(/[0-9.]+/g).map(Number);
        const [x, y, w, h] = rect.map(Math.round);
        const data = context.getImageData(x, y, Math.max(w, 1), Math.max(h, 1)).data;
        let inked = 0;
        for (let i = 0; i < data.length; i += 4) {
            const off = Math.max(Math.abs(data[i] - r), Math.abs(data[i + 1] - g), Math.abs(data[i + 2] - b));
            if (off <= near) inked++;
        }
        return inked;
    });
}"""


def post(url):
    return json.load(urllib.request.urlopen(urllib.request.Request(url, method="POST")))


def a_task(boss):
    """A task of a run of the hello pipeline that has ended, for a deep page."""
    run = post(f"{boss}/api/start-run/hello")
    deadline = time.monotonic() + 60
    while run["state"] == "running":
        assert time.monotonic() < deadline, f"run {run['id']} never ended"
        time.sleep(0.2)
        run = json.load(urllib.request.urlopen(f"{boss}/api/run/{run['id']}"))
    return run["stages"][0]["tasks"][0]["id"]


def wire_bytes(url, headers):
    """Every byte the boss answers a GET of `url` with, sent the request headers given."""
    parts = urlparse(url)
    lines = [f"GET {parts.path}{'?' + parts.query if parts.query else ''} HTTP/1.1"]
    lines += [f"{name}: {value}" for name, value in headers.items() if not name.startswith(":")]
    request = ("\r\n".join(lines) + "\r\n\r\n").encode()
    with socket.create_connection((parts.hostname, parts.port)) as connection:
        connection.sendall(request)
        reader = connection.makefile("rb")
        head = b""
        while not head.endswith(b"\r\n\r\n"):
            line = reader.readline()
            assert line, f"{url}: the boss closed the connection mid-headers"
            head += line
        fields = {}
        for line in head.decode("latin-1").split("\r\n")[1:]:
            if ":" in line:
                name, value = line.split(":", 1)
                fields[name.strip().lower()] = value.strip()
        assert head.startswith(b"HTTP/1.1 200"), head
        if "content-length" in fields:
            body = len(reader.read(int(fields["content-length"])))
        else:
            assert fields.get("transfer-encoding") == "chunked", fields
            body = 0
            while True:
                size_line = reader.readline()
                size = int(size_line.split(b";")[0], 16)
                body += len(size_line) + len(reader.read(size + 2))
                if size == 0:
                    break
        return {"headers": len(head), "body": body, "encoding": fields.get("content-encoding")}


def load(browser, url, viewport, scheme):
    """Opens `url` cold with the app, its start and the fonts held back, never sent to the boss.
    Returns what the page shows, a screenshot, and the document and what blocked its rendering,
    each with the headers the browser sent for it."""
    context = browser.new_context(color_scheme=scheme, **VIEWPORTS[viewport])
    finished = []
    context.on("requestfinished", lambda request: finished.append(request))
    page = context.new_page()
    # The protocol's own interception, not Playwright's routes: those take every request, and
    # then report only some of the headers the browser sends.
    cdp = context.new_cdp_session(page)
    held = []
    cdp.on("Fetch.requestPaused", lambda paused: held.append(paused["request"]["url"]))
    cdp.send("Fetch.enable", {"patterns": [{"urlPattern": "*" + kind} for kind in HELD]})
    try:
        # Not DOMContentLoaded, which waits for the app's module script, held back here.
        page.goto(url, wait_until="commit")
        # Two frames once the document is parsed, which the browser draws only once nothing
        # blocks rendering: whatever it can paint, it has.
        try:
            page.wait_for_function(
                """() => document.readyState !== "loading" && new Promise((done) =>
                    requestAnimationFrame(() => requestAnimationFrame(() => done(true))))""",
                timeout=10_000,
            )
        except TimeoutError:
            raise AssertionError(f"{url}: nothing painted in 10 s without {held}") from None
        kinds = {urlparse(held_url).path.rsplit(".", 1)[-1] for held_url in held}
        assert kinds == {"wasm", "js", "woff2"}, f"held only {kinds}: nothing to hold back?"
        assert page.evaluate("() => !document.body.hasAttribute('data-started')"), "app started"
        shown = page.evaluate(VISIBLE)
        # Not Playwright's screenshot, which waits for the fonts.
        png = cdp.send("Page.captureScreenshot", {"format": "png"})["data"]
        blocking = page.evaluate(
            "() => performance.getEntriesByType('resource')"
            ".filter((e) => e.renderBlockingStatus === 'blocking').map((e) => e.name)"
        )
        requests = {
            request.url: request.all_headers()
            for request in finished
            if request.url == url or request.url in blocking
        }
        return shown, png, requests
    finally:
        context.close()


def check(browser, inker, url, viewport, scheme):
    name = f"{viewport} {scheme} {urlparse(url).path}"
    shown, png, requests = load(browser, url, viewport, scheme)
    names = {item["what"] for item in shown}
    nav = {"Pipelines", "Workers", "Settings", "Users", "Log In"}
    assert nav <= names, f"{name}: the header lacks {nav - names}: {names}"
    inked = inker.evaluate(INK, {"png": png, "boxes": shown, "near": NEAR})
    blank = [item["what"] for item, ink in zip(shown, inked) if ink < INKED]
    assert not blank, f"{name}: drawn, but not visibly painted: {blank}"
    total = 0
    sizes = {}
    assert url in requests, f"{name}: the document was not requested"
    for request_url, headers in requests.items():
        size = wire_bytes(request_url, headers)
        sizes[urlparse(request_url).path] = size
        total += size["headers"] + size["body"]
    assert total <= FIRST_BURST, f"{name}: the first paint takes {total} bytes: {sizes}"
    print(f"PASS {name}: {len(shown)} things painted, {total} bytes {json.dumps(sizes)}")


def main():
    if len(sys.argv) != 2:
        raise SystemExit("usage: first_paint.py http://127.0.0.1:7357")
    boss = sys.argv[1]
    pages = [boss + "/", f"{boss}/task/{a_task(boss)}"]
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(args=["--no-sandbox", "--disable-dev-shm-usage"])
        try:
            inker = browser.new_page()
            for url in pages:
                for viewport in VIEWPORTS:
                    for scheme in SCHEMES:
                        check(browser, inker, url, viewport, scheme)
        finally:
            browser.close()


if __name__ == "__main__":
    main()
