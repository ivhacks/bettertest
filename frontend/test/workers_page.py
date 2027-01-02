#!/usr/bin/env python3
"""The workers page with the widest values a real worker shows, in Chromium and WebKit.

From 1250px each worker is a line, and its short facts are whole whatever they hold: an IP up to
255.255.255.255, its arch, version, busy up to 16/16, memory up to 1023.9/1023.9 GiB, its disk up
to "low 1022/1023 GiB", its uptime, up a year or down one, and a sweep under way ("sweeping",
"waiting to sweep", beside 16 running tasks). Live, at 1250 to 1440px, the hand-tuned column
widths cut "192.168.8.220", "100.90.127.116" and "123.4/125.7 GiB", and a column of its own cut
"swept 16h 07m ago" to "swep…" or "w…". Only the
free text (the worker's name, its labels, what runs on it, why it is down)
ends in an ellipsis, the whole of it in the cell's title, and a host longer than any IPv4 (IPv6,
a DNS name) does the same rather than widen its column. The rows are one line each, as tall as
each other, their cells under their headings, so they read as one table; the columns stay put as
the uptime counts each second; the page never scrolls sideways. At 320 and 390px, where each
worker is a block, nothing is cut short either. An online worker shows a pulsing green dot; an
offline one, an unplugged ethernet cable. With reduced motion the dot stays still.
"""

import copy
import sys

import shell

LINE = [1250, 1280, 1440, 1920]
PHONES = [320, 390]
NOW = 40_000_000_000
GIB = 1 << 30
HOUR = 3_600_000


def worker(url, hostname, arch, memory, disk, since, tasks=0, capacity=8, sweep="idle", swept=None):
    return {
        "url": url,
        "info": {
            "hostname": hostname,
            "arch": arch,
            "version": "0.12.10",
            "labels": ["x86", "kvm", "playwright", "gpu", "pcba-rig-7"],
            "capacity": capacity,
        },
        "since": since,
        "problem": None,
        "tasks": [
            {
                "id": f"00000000-0000-0000-0000-{n:012x}",
                "pipeline": "bettertest",
                "run": "6dfde700-0000-0000-0000-000000000001",
                "task": f"packages_{n}",
            }
            for n in range(tasks)
        ],
        "stats": {
            "memory_total": memory[0],
            "memory_available": memory[1],
            "disk_total": disk[0],
            "disk_available": disk[1],
            "sweep": sweep,
            "swept": swept,
        },
    }


# Each worker, and the short facts its row must show whole.
EXTREMES = [
    (
        # Every short fact at its widest: up a year, a low disk waiting to sweep.
        worker(
            "http://255.255.255.255:7358",
            "ci-worker-03.lab.example.com",
            "aarch64",
            (round(1023.9 * GIB), 0),
            (1023 * GIB, GIB),
            NOW - 8759 * HOUR - 59 * 60_000,
            tasks=16,
            capacity=16,
            sweep="waiting",
        ),
        [
            "255.255.255.255",
            "aarch64",
            "0.12.10",
            "16/16",
            "1023.9/1023.9 GiB",
            "low 1022/1023 GiB",
            "up 8759h 59m",
            "waiting to sweep",
        ],
    ),
    (
        worker(
            "http://192.168.8.220:7358",
            "real-live",
            "x86_64",
            (round(125.7 * GIB), round(2.3 * GIB)),
            (931 * GIB, 485 * GIB),
            NOW - 59 * 60_000 - 51_000,
            tasks=1,
            swept={"at": (NOW - 2 * HOUR) // 1000 * 1000, "freed": 3_200_000_000},
        ),
        ["192.168.8.220", "x86_64", "123.4/125.7 GiB", "446/931 GiB", "1/8"],
    ),
    (
        worker(
            "http://100.90.127.116:7358",
            "tailnet-builder",
            "x86_64",
            (4_096_000_000, 3_450_000_000),
            (500 * GIB, 19 * GIB),
            NOW - 23 * HOUR,
            sweep="sweeping",
        ),
        ["100.90.127.116", "0.6/3.8 GiB", "low 481/500 GiB", "0/8", "sweeping"],
    ),
    (
        worker(
            "http://[2001:db8:85a3:1f00:8a2e:370:7334:42]:7358",
            "v6-only",
            "x86_64",
            (16 * GIB, 8 * GIB),
            (100 * GIB, 50 * GIB),
            NOW - 5 * 60_000,
        ),
        ["x86_64", "8.0/16.0 GiB", "50/100 GiB", "up 5m 00s"],
    ),
    (
        worker(
            "http://build-farm-node-17.example.internal:7358",
            "build-farm-node-17.example.internal",
            "x86_64",
            (64 * GIB, 60 * GIB),
            (2 * 1024 * GIB, 1024 * GIB),
            NOW - 30_000,
        ),
        ["x86_64", "4.0/64.0 GiB", "1/2 TiB", "up 30s"],
    ),
    (
        {
            "url": "http://[fd7a:115c:a1e0:ab12:4843:cd96:6258:b240]:7358",
            "info": None,
            "since": NOW - 8759 * HOUR - 59 * 60_000,
            "problem": "could not reach http://[fd7a:115c:a1e0:ab12:4843:cd96:6258:b240]:7358/events: connection refused",
            "tasks": [],
        },
        ["down 8759h 59m"],
    ),
]
WORKERS = {"now": NOW, "workers": [w for w, _ in EXTREMES]}
# Hosts longer than any IPv4: their column stays as wide as 255.255.255.255, and they end in an
# ellipsis with the whole host in the cell's title.
LONG_HOSTS = ["2001:db8:85a3:1f00:8a2e:370:7334:42", "build-farm-node-17.example.internal", "fd7a:115c:a1e0:ab12:4843:cd96:6258:b240"]

# Each row: its height, and each cell's text, title, box, the right edge its text may reach (less
# an ellipsis where the text goes on past the cell), and where each `whole` string in it ends.
MEASURE = """(whole) => {
    const table = document.querySelector('table.workers');
    const ellipsis = (cell) => {
        const span = document.createElement('span');
        span.textContent = '\\u2026';
        cell.append(span);
        const width = span.getBoundingClientRect().width;
        span.remove();
        return width;
    };
    const ends = (cell, text) => {
        const walker = document.createTreeWalker(cell, NodeFilter.SHOW_TEXT);
        // The cell's text as one string, and which text node each character is in.
        let all = '';
        const nodes = [];
        while (walker.nextNode()) { nodes.push([all.length, walker.currentNode]); all += walker.currentNode.textContent; }
        const at = all.indexOf(text);
        if (at < 0) return null;
        const place = (i) => {
            let [start, node] = nodes[0];
            for (const [s, n] of nodes) if (s <= i) [start, node] = [s, n];
            return [node, i - start];
        };
        const range = document.createRange();
        range.setStart(...place(at));
        range.setEnd(...place(at + text.length - 1));
        range.setEnd(range.endContainer, range.endOffset + 1);
        const rects = [...range.getClientRects()].filter(r => r.width);
        return {right: Math.max(...rects.map(r => r.right)), width: range.getBoundingClientRect().width,
                lines: new Set(rects.map(r => Math.round(r.top + r.height / 2))).size};
    };
    const lines = (cell) => {
        const range = document.createRange();
        range.selectNodeContents(cell);
        const rects = [...range.getClientRects()].filter(r => r.width && r.height);
        return new Set(rects.map(r => Math.round(r.top + r.height / 2))).size;
    };
    return {
        head: [...table.querySelectorAll('thead th')].map(th => {
            const box = th.getBoundingClientRect();
            return {left: box.left, right: box.right};
        }),
        rows: [...table.querySelectorAll('tbody tr')].map((row, r) => ({
            height: row.getBoundingClientRect().height,
            cells: [...row.cells].map(cell => {
                const box = cell.getBoundingClientRect();
                const style = getComputedStyle(cell);
                const shown = box.width > 0 && style.display !== 'none';
                // A cell that clips may show its text to the edge its padding leaves, less an
                // ellipsis where the text goes on past it; one that does not, a pixel further.
                const clips = style.overflowX !== 'visible';
                const goesOn = clips && cell.scrollWidth > cell.clientWidth;
                // From its box, not clientWidth, which rounds: WebKit's columns are fractions of a pixel.
                const edge = box.right - parseFloat(style.borderRightWidth) - parseFloat(style.paddingRight) + (clips ? 0.01 : 1);
                const range = document.createRange();
                range.selectNodeContents(cell);
                const text = range.getBoundingClientRect();
                const links = [...cell.querySelectorAll('a')];
                return {
                    text: cell.textContent, links: links.map(a => a.textContent),
                    class: cell.className, title: cell.getAttribute('title'), shown,
                    left: box.left, right: box.right, width: box.width, colspan: cell.colSpan,
                    lines: shown ? lines(cell) : 0,
                    // How much of its first link shows, less an ellipsis where the text goes on.
                    link: links.length ? Math.min(links[0].getBoundingClientRect().right, edge - (goesOn ? ellipsis(cell) : 0)) - links[0].getBoundingClientRect().left : null,
                    // Cut short: its text reaches past the room its padding leaves.
                    cut: shown && (goesOn || text.right > edge),
                    whole: Object.fromEntries(whole[r].map(w => {
                        const end = shown && ends(cell, w);
                        return end ? [w, {...end, fits: end.right <= edge - (goesOn ? ellipsis(cell) : 0)}] : [];
                    }).filter(e => e.length)),
                };
            }),
        })),
        page: [document.documentElement.scrollWidth, document.documentElement.clientWidth],
        table: table.getBoundingClientRect().width,
        room: table.parentElement.clientWidth,
    };
}"""


def settle(page, url):
    page.goto(url)
    page.wait_for_selector("table.workers td.worker", state="attached")
    page.evaluate("document.fonts.ready")
    page.wait_for_timeout(300)


def measure(page):
    return page.evaluate(MEASURE, [whole for _, whole in EXTREMES])


def on_a_phone(text):
    """Whether a phone shows this fact: memory, disk, uptime and a sweep under way. The IP, arch,
    version and busy wait for 1250px."""
    return text.endswith("iB") or text.startswith(("up ", "down ")) or "sweep" in text


def short_facts_whole(got, where, shown=lambda text: True):
    failures = []
    for (w, whole), row in zip(EXTREMES, got["rows"]):
        found = {}
        for cell in row["cells"]:
            found.update(cell["whole"])
        for text in filter(shown, whole):
            end = found.get(text)
            if end is None:
                failures.append(f"{where}: {w['url']} shows no {text!r}")
            elif not end["fits"] or end["lines"] != 1:
                failures.append(f"{where}: {w['url']}'s {text!r} is cut short ({end})")
    return failures


def free_text_titled(got, where):
    """What is cut short is free text or a long host, with the whole of it in the cell's title."""
    failures = []
    for (w, _), row in zip(EXTREMES, got["rows"]):
        for cell in row["cells"]:
            if not cell["cut"]:
                continue
            title = cell["title"] or ""
            # The running tasks' title names each in full.
            if not all(part in title for part in cell["links"] or [cell["text"]]):
                failures.append(f"{where}: {w['url']}: {cell['text']!r} is cut short, titled {title!r}")
    return failures


def tasks_clickable(got, where):
    """The first task a worker runs shows enough to click, 24px of it, beside a sweep under way
    too: at 1250px, "waiting to sweep" once left it no room at all."""
    return [
        f"{where}: {w['url']} shows {cell['link']:.0f}px of {cell['links'][0]!r}"
        for (w, _), row in zip(EXTREMES, got["rows"])
        for cell in row["cells"]
        if cell["links"] and cell["link"] < 24
    ]


def one_table(got, where):
    failures = []
    heights = [row["height"] for row in got["rows"]]
    if max(heights) - min(heights) > 0.5:
        failures.append(f"{where}: rows {heights}px tall")
    for (w, _), row in zip(EXTREMES, got["rows"]):
        for cell in row["cells"]:
            if cell["shown"] and cell["lines"] > 1:
                failures.append(f"{where}: {w['url']}: {cell['text']!r} takes {cell['lines']} lines")
    # Every cell starts where a heading does, and ends where one ends: the rows line up.
    lefts = [th["left"] for th in got["head"]]
    rights = [th["right"] for th in got["head"]]
    for (w, _), row in zip(EXTREMES, got["rows"]):
        for cell in row["cells"]:
            if not any(abs(cell["left"] - x) < 0.5 for x in lefts) or not any(abs(cell["right"] - x) < 0.5 for x in rights):
                failures.append(f"{where}: {w['url']}: {cell['text']!r} is not under a heading")
    # A long host takes no more of the line than 255.255.255.255, which stays a few pixels clear of
    # the column's edge: flush against it, WebKit drew it "255.255.255.25…" though it fit.
    ip = next(c for c in got["rows"][0]["cells"] if "255.255.255.255" in c["whole"])
    widest = ip["whole"]["255.255.255.255"]["width"]
    if ip["width"] - 12 - widest < 4:
        failures.append(f"{where}: 255.255.255.255 is {widest}px in a {ip['width']}px column")
    for row in got["rows"]:
        for cell in row["cells"]:
            host = next((h for h in LONG_HOSTS if cell["text"] == h), None)
            if host is None or cell["class"] != "address":
                continue
            # Its padding, and a character to spare.
            if cell["width"] > widest * 16 / 15 + 12 + 0.5:
                failures.append(f"{where}: {host} widens its column to {cell['width']}px")
            if cell["cut"] and cell["title"] != host:
                failures.append(f"{where}: {host} is cut short, titled {cell['title']!r}")
    return failures


def no_idle_sweep(got, where):
    """How the last sweep went is the Sweep button's name, not a part of the row: idle, it is no
    news, and a cell of its own cut it to "w…"."""
    return [
        f"{where}: {w['url']} shows {cell['text']!r}"
        for (w, _), row in zip(EXTREMES, got["rows"])
        for cell in row["cells"]
        if "swept" in cell["text"]
    ]


def fits(got, where):
    failures = []
    if got["page"][0] > got["page"][1]:
        failures.append(f"{where}: the page is {got['page'][0]}px wide in {got['page'][1]}px")
    if got["table"] > got["room"] + 0.5:
        failures.append(f"{where}: the table is {got['table']}px wide in {got['room']}px")
    return failures


def on_a_line(engines, base):
    failures = []
    for name, engine in engines:
        for width in LINE:
            context = engine.new_context(viewport={"width": width, "height": 900})
            page = context.new_page()
            settle(page, f"{base}/workers")
            got = measure(page)
            where = f"{name} {width}px"
            failures += short_facts_whole(got, where) + free_text_titled(got, where)
            failures += one_table(got, where) + fits(got, where) + no_idle_sweep(got, where)
            failures += tasks_clickable(got, where)
            context.close()
    assert not failures, "\n".join(failures)


def in_blocks(engines, base):
    failures = []
    for name, engine in engines:
        for width in PHONES:
            for touch in (False, True):
                context = engine.new_context(
                    viewport={"width": width, "height": 900}, is_mobile=touch, has_touch=touch
                )
                page = context.new_page()
                settle(page, f"{base}/workers")
                got = measure(page)
                where = f"{name} {width}px{' touch' if touch else ''}"
                failures += short_facts_whole(got, where, on_a_phone) + fits(got, where)
                failures += no_idle_sweep(got, where)
                for (w, _), row in zip(EXTREMES, got["rows"]):
                    for cell in row["cells"]:
                        if cell["cut"]:
                            failures.append(f"{where}: {w['url']}: {cell['text']!r} is cut short")
                        # A worker's name, why it is down and what runs on it show, never squeezed
                        # to a sliver (a name 0px wide, on 28 lines, once).
                        free = cell["class"] in ("worker", "problem", "tasks") and cell["text"]
                        if free and (not cell["shown"] or cell["width"] < 40):
                            failures.append(f"{where}: {w['url']}: {cell['text']!r} is {cell['width']}px wide, on {cell['lines']} lines")
                context.close()
    assert not failures, "\n".join(failures)


# A worker alone, whose uptime counts seconds: the widest in its column, so its every tick could
# move the columns.
TICKING = {
    "now": NOW,
    "workers": [
        worker(
            "http://192.168.8.220:7358",
            "real-live",
            "x86_64",
            (round(125.7 * GIB), round(2.3 * GIB)),
            (931 * GIB, 485 * GIB),
            NOW - 9 * 60_000 - 50_500,
            tasks=1,
        )
    ],
}


# Pass green #288d60, as rgb.
PASS = "rgb(40, 141, 96)"

PRESENCE = """() => [...document.querySelectorAll('table.workers tbody tr')].map(row => {
    const cell = row.querySelector('td.online');
    const mark = cell && (cell.querySelector('.dot') || cell.querySelector('svg'));
    const box = mark ? mark.getBoundingClientRect() : {width: 0, height: 0};
    const style = mark ? getComputedStyle(mark) : null;
    const cellStyle = cell ? getComputedStyle(cell) : null;
    return {
        down: row.classList.contains('down'),
        label: cell && cell.getAttribute('aria-label'),
        role: cell && cell.getAttribute('role'),
        title: cell && cell.getAttribute('title'),
        shown: !!(cell && cellStyle.display !== 'none' && cell.getBoundingClientRect().width),
        width: box.width,
        height: box.height,
        fill: style && (style.backgroundColor || style.fill),
        animation: style && style.animationName,
        outline: style && style.outlineStyle,
        border: style && style.borderTopWidth,
        stroke: mark && mark.querySelector('path') ? getComputedStyle(mark.querySelector('path')).stroke : 'none',
    };
})"""


def online_and_offline(engines, base):
    """An up worker's Online cell is a pulsing pass-green dot; a down one's, an unplugged cable.
    Reduced motion leaves the dot still. Both marks show on a phone too."""
    failures = []
    for name, engine in engines:
        for width, motion in [(1280, "no-preference"), (1280, "reduce"), (320, "no-preference"), (390, "reduce")]:
            context = engine.new_context(
                viewport={"width": width, "height": 900},
                reduced_motion=motion,
            )
            page = context.new_page()
            settle(page, f"{base}/workers")
            got = page.evaluate(PRESENCE)
            where = f"{name} {width}px {motion}"
            if len(got) != len(EXTREMES):
                failures.append(f"{where}: {len(got)} rows, expected {len(EXTREMES)}")
                context.close()
                continue
            for (w, _), row in zip(EXTREMES, got):
                want = "Offline" if w.get("info") is None else "Online"
                if not row["shown"]:
                    failures.append(f"{where}: {w['url']} hides its Online cell")
                if row["role"] != "img" or row["label"] != want or row["title"] != want:
                    failures.append(f"{where}: {w['url']} is {row['label']!r} titled {row['title']!r}, expected {want}")
                if row["down"] != (want == "Offline"):
                    failures.append(f"{where}: {w['url']} row down={row['down']} but {want}")
                if min(row["width"], row["height"]) < 8:
                    failures.append(f"{where}: {w['url']} mark is {row['width']}x{row['height']}")
                if want == "Online":
                    if row["fill"] != PASS:
                        failures.append(f"{where}: {w['url']} dot is {row['fill']}, not {PASS}")
                    if row["outline"] not in (None, "none") or row["border"] not in (None, "0px"):
                        failures.append(f"{where}: {w['url']} dot has outline {row['outline']} border {row['border']}")
                    pulsing = row["animation"] not in (None, "none")
                    if motion == "reduce" and pulsing:
                        failures.append(f"{where}: {w['url']} still pulses ({row['animation']})")
                    if motion != "reduce" and not pulsing:
                        failures.append(f"{where}: {w['url']} does not pulse")
                elif row["stroke"] not in (None, "none"):
                    failures.append(f"{where}: {w['url']} cable has stroke {row['stroke']}")
            context.close()
    assert not failures, "\n".join(failures)


def columns_stay_put(engines, base):
    """Over four ticks of the uptime ("up 9m 50s" to "up 9m 54s"), every heading keeps its place."""
    failures = []
    try:
        shell.WORKERS = shell.part("Workers", TICKING)
        for name, engine in engines:
            for width in [1250, 1440]:
                context = engine.new_context(viewport={"width": width, "height": 900})
                page = context.new_page()
                settle(page, f"{base}/workers")
                seen = []
                for _ in range(5):
                    got = page.evaluate("""() => ({
                        since: document.querySelector('table.workers td.since').textContent,
                        edges: [...document.querySelectorAll('table.workers thead th')].map(th => th.getBoundingClientRect().left),
                    })""")
                    seen.append(got)
                    page.wait_for_timeout(1000)
                times = {s["since"] for s in seen}
                if len(times) < 3:
                    failures.append(f"{name} {width}px: the uptime did not count: {times}")
                for s in seen[1:]:
                    moved = [round(b - a, 2) for a, b in zip(seen[0]["edges"], s["edges"]) if abs(b - a) > 0.01]
                    if moved:
                        failures.append(f"{name} {width}px: at {s['since']!r} the columns moved by {moved}")
                context.close()
    finally:
        shell.WORKERS = shell.part("Workers", WORKERS)
    assert not failures, "\n".join(failures)


def main():
    shell.require_fresh_dist()
    shell.WORKERS = shell.part("Workers", WORKERS)
    server, base = shell.start_server()
    from playwright.sync_api import sync_playwright

    failed = 0
    try:
        with sync_playwright() as playwright:
            chromium = playwright.chromium.launch(args=["--no-sandbox", "--disable-dev-shm-usage"])
            webkit = playwright.webkit.launch()
            engines = [("chromium", chromium), ("webkit", webkit)]
            for test in [on_a_line, in_blocks, columns_stay_put, online_and_offline]:
                try:
                    test(engines, base)
                    print(f"PASS {test.__name__}")
                except AssertionError as error:
                    failed += 1
                    print(f"FAIL {test.__name__}\n{error}")
            webkit.close()
            chromium.close()
    finally:
        server.shutdown()
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
