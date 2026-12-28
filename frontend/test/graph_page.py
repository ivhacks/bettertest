"""The graph of a run's tasks, over its results, in Chromium and WebKit: soundslurp's own shape (609
tasks in ten groups), one with 3,000 tasks in a group, and a tangle: groups that need each other
both ways, tasks of no group, titles longer than any group, every state. The 12/28 review of the graph
found wires drawn across groups, titles cut by their outline, squares of 15px with room for 24, and
groups too small to click in that lit up only at their edge.

- no wire touches a group it passes, frame, tasks, tab or title: the drawn path, a point every pixel,
  stays 5px off, and off its own two but where it leaves and arrives; the browser's own fill test of
  each group's shapes says so too; and a screenshot with the wires differs from one without only
  outside every group;
- a wire goes across, up and down, turning by one length of 45 degrees, and no two run closer than
  6px side by side; every group that needs another has a wire from it, with its arrow's tip on it;
- each title's letters, as painted, stay 3px or more inside its outline on every side, in both color
  schemes, zoomed or not; no title or task name reaches its frame; titles are in the words' font,
  14 to 16px and semibold, tasks' names in the code font; titles stand out from the ground 7 to 1;
- a title's outline is one line a pixel wide, in the group's color, that ends on the raised tab;
- at 1857 by 900, 1440 by 900 and 1280 by 800 all of soundslurp's tasks are there to click, by name
  or as a square of 24px, the graph inside the window (at 800px, a fifth more, scrolled), and its large
  groups closer to `build` than its small ones;
- every pixel across the squares of a group, the gaps between them too, is some task's, which a
  click there opens;
- a group too small to click in lights up whole when hovered, wherever the pointer is on it: frame,
  tab, title and tasks, each with 22% white; pressed, it is white, its title black; released, it fades
  back over 420ms; a click or Enter lists its tasks. A group with squares to click lights only its
  frame and title;
- hovering a task lights it and the wires to what it needs, and dims the other tasks to 0.72, no
  more; every task keeps its state's fill, with no outline;
- on a phone, 390 and 320px wide, the groups stand in one column, what is needed first on top, nothing
  past the window's edge; what can be tapped is 44px; a group with too many tasks for that is one thing
  to tap;
- resizing the window, and scrolling, leaves a graph that fits as one opened there.

Given the message of a boss's stream with soundslurp's run in it, a file, the script holds that very run
to the same: `graph_page.py snapshot.json`.

The boss is shell.py's stand-in. Like shell.py, it runs in Playwright's image (see shell_nav.rs).
"""

import base64
import functools
import json
import multiprocessing
import re
import sys
import time
import traceback
import uuid
from concurrent.futures import ProcessPoolExecutor, as_completed

import shell

RUN = "5e1f7e57-0000-4000-8000-000000000001"
DESKTOPS = [(1857, 900), (1440, 900), (1280, 800)]
PHONES = [(390, 844), (320, 640)]
SCHEMES = ["dark", "light"]
SOUNDSLURP = [
    ("build", 5, "#3b82f6", 21), ("checks", 4, "#a855f7", 10), ("api", 15, "#14b8a6", 16),
    ("browser", 16, "#f59e0b", 16), ("startup & proxy", 8, "#ef4444", 32),
    ("soundscrape formats & tags", 127, "#22c55e", 75), ("soundscrape parsing", 132, "#ec4899", 79),
    ("soundscrape cover art", 110, "#6366f1", 85), ("soundscrape lookups", 100, "#b45309", 83),
    ("soundscrape cli & pipeline", 92, "#64748b", 100),
]
LARGE = [name for name, size, *_ in SOUNDSLURP if size > 90]
SMALL = [name for name, size, *_ in SOUNDSLURP if size < 90 and name != "build"]
STATES = ["pass", "pass", "fail", "running", "pending", "skipped", "pass"]
# Each state's fill, in both color schemes.
FILLS = {"pass": (40, 141, 96), "fail": (241, 62, 28), "running": (44, 84, 192),
         "pending": (6, 155, 222), "skipped": (91, 90, 92), "cancelled": (138, 68, 254)}
GRAPH = ".page:not([hidden]) .graph-view svg"


def task(name, group=None, needs=()):
    return {**shell.pipedef_task(name), "group": group, "needs": list(needs)}


def run_of(pipeline, tasks, colors, states):
    """A pipeline's snapshot, its one run with these states in turn."""
    ran = [
        {**shell.task_run(str(uuid.UUID(int=(7 << 100) + i)), t["name"]), "state": states(i)}
        for i, t in enumerate(tasks)
    ]
    run = {"id": RUN, "pipeline": pipeline, "state": "fail", "commit": None, "tasks": ran}
    body = shell.pipeline_of(pipeline, [], [run])
    body["pipeline"]["Ok"] = {"tasks": tasks, "sandboxes": {}, "groups": colors}
    return shell.part("Pipeline", body)


def soundslurp():
    """Every group needs `build`; a task's name is as long as its group's longest."""
    tasks = []
    for group, size, _, longest in SOUNDSLURP:
        needs = [] if group == "build" else ["build_0"]
        word = re.sub(r"\W+", "_", group)
        names = [f"{word}_{i}" for i in range(size)]
        names[-1] = names[-1].ljust(longest, "x")
        tasks += [task(name, group, needs) for name in names]
    colors = {group: color for group, _, color, _ in SOUNDSLURP}
    return run_of("soundslurp", tasks, colors, lambda i: "fail" if i == 400 else "pass")


def dense():
    tasks = [task("compile", "build"), task("lint", "build")]
    tasks += [task(f"unit_{i}", "unit tests", ["compile"]) for i in range(3000)]
    tasks += [task(f"net_{i}", "network", ["compile"]) for i in range(40)]
    tasks += [task(f"publish_{i}", "publish", ["unit_0", "net_0"]) for i in range(3)]
    colors = {"build": "#da8b45", "unit tests": "#3fb950", "network": "#79c0ff",
              "publish": "#d2a8ff"}
    return run_of("dense", tasks, colors, lambda i: "fail" if i % 97 == 50 else "pass")


def tangle():
    """Groups that need several others, both ways between some, with tasks of none among them."""
    words = ["checkout", "a title longer than any group is wide, with more to say & then some",
             "lint", "unit & integration", "Prüfung", "images", "end to end", "docs", "pack"]
    tasks = [task("clone")]
    for i, group in enumerate(words):
        needs = [f"g{j}_0" for j in range(i) if (i * 5 + j * 3) % 4 < 2] or ["clone"]
        tasks += [task(f"g{i}_{k}", group, needs if k == 0 else ()) for k in range(1 + i * 7 % 30)]
    tasks.append(task("approve", None, ["g3_0", "g4_0"]))
    # Back into groups others already need.
    tasks.append(task("again", "checkout", ["g3_0"]))
    tasks.append(task("retry", "unit & integration", ["g6_0", "approve"]))
    tasks.append(task("deploy", None, ["g8_0", "g7_0", "retry"]))
    hues = ["#da8b45", "#8b949e", "#a371f7", "#3fb950", "#f78166", "#d2a8ff", "#79c0ff"]
    colors = {group: hues[i % len(hues)] for i, group in enumerate(words)}
    return run_of("tangle", tasks, colors, lambda i: STATES[i * i % len(STATES)])


# What is on screen, in px of the window. A wire is its drawn path, a point every pixel, and its corners.
MEASURE = """(graph) => {
    const svg = document.querySelector(graph);
    const box = (e) => { const b = e.getBoundingClientRect(); return [b.left, b.top, b.right, b.bottom]; };
    const drawn = (path) => {
        const on = path.getScreenCTM(), long = path.getTotalLength(), points = [];
        for (let at = 0; at <= Math.ceil(long); at++) {
            const p = path.getPointAtLength(Math.min(at, long));
            points.push([p.x * on.a + on.e, p.y * on.d + on.f]);
        }
        return points;
    };
    const corners = (path) => [...path.getAttribute('d').matchAll(/(-?[\\d.]+),(-?[\\d.]+)/g)]
        .map(([, x, y]) => [+x, +y]);
    const groups = [...svg.querySelectorAll('.graph-group')].map((g) => {
        const bar = g.querySelector('.group-bar'), text = g.querySelector('.group-label');
        const frame = box(g.querySelector('.group-frame'));
        const outline = g.querySelector('.group-label-frame');
        const parts = {frame, ...(outline && {title: box(outline), text: box(text)})};
        const all = Object.values(parts);
        return {
            name: text ? text.textContent : '',
            says: bar ? bar.getAttribute('aria-label') : '',
            parts,
            whole: [0, 1, 2, 3].map((side) => Math[side < 2 ? 'min' : 'max'](...all.map((b) => b[side]))),
            cells: [...g.querySelectorAll('.task-cell')].map(box),
            rows: [...g.querySelectorAll('.task-row-hit')].map(box),
            names: [...g.querySelectorAll('.task-name')].map((name) => [name.textContent, box(name)]),
            dense: [...g.querySelectorAll('.task-dense')].map(box),
        };
    });
    const wires = [...svg.querySelectorAll('.pcb-edge')].map((wire) => ({
        from: +wire.dataset.src,
        to: +wire.dataset.dst,
        points: drawn(wire.querySelector('.pcb-wire')),
        corners: corners(wire.querySelector('.pcb-wire')),
        arrow: box(wire.querySelector('.pcb-arrow')),
        // Where the browser says a point of the wire is in a group's own shapes.
        inside: [...svg.querySelectorAll('.group-frame, .group-label-frame, .dense-hit')].filter((shape) => {
            const path = wire.querySelector('.pcb-wire'), long = path.getTotalLength();
            for (let at = 4; at < long - 1; at += 3) {
                if (shape.isPointInFill(path.getPointAtLength(at))) return true;
            }
            return false;
        }).length,
    }));
    const main = svg.closest('main');
    return {
        svg: box(svg), main: box(main), groups, wires,
        scrolls: [main.scrollWidth - main.clientWidth,
            document.documentElement.scrollWidth - document.documentElement.clientWidth],
        clear: main.getBoundingClientRect().top + main.clientHeight,
    };
}"""

# In `after`, a screenshot (base64) at `scale` pixels a px, what differs from `before`: how many pixels, and
# the first few of those in `boxes`.
DIFFERENCE = """async ([before, after, boxes, scale]) => {
    const read = async (png) => {
        const bytes = Uint8Array.from(atob(png), (c) => c.charCodeAt(0));
        const bitmap = await createImageBitmap(new Blob([bytes], {type: 'image/png'}));
        const canvas = new OffscreenCanvas(bitmap.width, bitmap.height);
        const context = canvas.getContext('2d');
        context.drawImage(bitmap, 0, 0);
        return context.getImageData(0, 0, bitmap.width, bitmap.height);
    };
    const [a, b] = [await read(before), await read(after)];
    let changed = 0;
    const inside = [];
    for (let y = 0; y < a.height; y++) {
        for (let x = 0; x < a.width; x++) {
            const i = (y * a.width + x) * 4;
            if ([0, 1, 2].every((k) => Math.abs(a.data[i + k] - b.data[i + k]) <= 6)) continue;
            changed++;
            const [px, py] = [(x + 0.5) / scale, (y + 0.5) / scale];
            // A box may be half a pixel from where the browser paints it.
            if (inside.length < 5 && boxes.some(([l, t, r, b]) => px > l + 1 && px < r - 1 && py > t + 1 && py < b - 1)) {
                inside.push([px, py]);
            }
        }
    }
    return {changed, inside};
}"""

# A title's painted letters, from a screenshot with them in one color (and nothing else in it) at `scale`
# pixels a px, and how near they come to the outline around them.
LETTERS = """async ([graph, png, indices, scale]) => {
    const bytes = Uint8Array.from(atob(png), (c) => c.charCodeAt(0));
    const bitmap = await createImageBitmap(new Blob([bytes], {type: 'image/png'}));
    const canvas = new OffscreenCanvas(bitmap.width, bitmap.height);
    const context = canvas.getContext('2d');
    context.drawImage(bitmap, 0, 0);
    return indices.map((index) => {
    const g = document.querySelectorAll(`${graph} .graph-group`)[index];
    const near = g.querySelector('.group-label').getBoundingClientRect();
    const [left, top] = [Math.max(0, Math.floor((near.left - 8) * scale)), Math.max(0, Math.floor((near.top - 8) * scale))];
    const [wide, high] = [Math.ceil((near.width + 16) * scale), Math.ceil((near.height + 16) * scale)];
    const {data} = context.getImageData(left, top, wide, high);
    const ink = [];
    for (let y = 0; y < high; y++) {
        for (let x = 0; x < wide; x++) {
            const i = (y * wide + x) * 4;
            if (data[i] > 128 && data[i + 1] < 90 && data[i + 2] > 128) {
                ink.push([(left + x + 0.5) / scale, (top + y + 0.5) / scale]);
            }
        }
    }
    const around = [];
    for (const path of g.querySelectorAll('.group-label-frame, .group-frame')) {
        const on = path.getScreenCTM(), long = path.getTotalLength();
        for (let at = 0; at < long; at += 0.5) {
            const p = path.getPointAtLength(at);
            const [x, y] = [p.x * on.a + on.e, p.y * on.d + on.f];
            if (x > near.left - 40 && x < near.right + 60 && y > near.top - 30 && y < near.bottom + 30) around.push([x, y]);
        }
    }
    let least = Infinity, where = null;
    for (const [x, y] of ink) {
        for (const [ox, oy] of around) {
            const far = Math.hypot(x - ox, y - oy);
            if (far < least) [least, where] = [far, [x, y, ox, oy]];
        }
    }
    const side = (n, pick) => ink.length ? pick(...ink.map((p) => p[n])) : null;
    return {ink: ink.length, least, where,
        letters: [side(0, Math.min), side(1, Math.min), side(0, Math.max), side(1, Math.max)]};
    });
}"""

# The color at each of `points` of a screenshot.
COLORS = """async ([png, points, scale]) => {
    const bytes = Uint8Array.from(atob(png), (c) => c.charCodeAt(0));
    const bitmap = await createImageBitmap(new Blob([bytes], {type: 'image/png'}));
    const canvas = new OffscreenCanvas(bitmap.width, bitmap.height);
    const context = canvas.getContext('2d');
    context.drawImage(bitmap, 0, 0);
    return points.map(([x, y]) => [...context.getImageData(Math.floor(x * scale), Math.floor(y * scale), 1, 1).data].slice(0, 3));
}"""


def settled(page):
    """Its fonts in, and drawn with them."""
    page.wait_for_selector(GRAPH)
    # Not `document.fonts.ready`, which is ready before the first of them starts to load too.
    page.wait_for_function("""() => ['--font', '--mono'].every((job) => {
        const name = getComputedStyle(document.documentElement).getPropertyValue(job).split(',')[0].replaceAll('"', '').trim();
        return [...document.fonts].some((f) => f.family.replaceAll('"', '') === name && f.status === 'loaded');
    })""")
    page.evaluate("() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)))")


def opened(browser, base, pipeline, width, height, **how):
    context = browser.new_context(viewport={"width": width, "height": height}, **how)
    page = context.new_page()
    page.goto(f"{base}/pipeline/{pipeline}?run={runs[pipeline]}")
    settled(page)
    return page


def measured(page):
    return page.evaluate(MEASURE, GRAPH)


@functools.cache
def seen(browser, base, pipeline, width, height, finger):
    """What a graph is on screen, and what the page said in the console as it came."""
    how = phone() if finger else {}
    context = browser.new_context(viewport={"width": width, "height": height}, **how)
    page = context.new_page()
    said = []
    page.on("pageerror", lambda error: said.append(str(error)))
    page.on("console", lambda m: said.append(m.text) if m.type == "error" else None)
    page.goto(f"{base}/pipeline/{pipeline}?run={runs[pipeline]}")
    settled(page)
    got = measured(page)
    context.close()
    return got, said


def picture(page):
    return base64.b64encode(page.screenshot(animations="disabled")).decode()


def phone(scheme="dark"):
    return {"has_touch": True, "color_scheme": scheme, "device_scale_factor": 2}


def outside(point, box, by):
    (x, y), (left, top, right, bottom) = point, box
    return x <= left - by or x >= right + by or y <= top - by or y >= bottom + by


# Every graph, at every size it is held to.
VIEWS = (
    [(name, *size, False) for name in ["soundslurp", "tangle", "dense"] for size in DESKTOPS]
    + [(name, *size, True) for name in ["soundslurp", "tangle", "dense"] for size in PHONES]
    + [("soundslurp", 1024, 768, True), ("tangle", 760, 900, False), ("tangle", 2560, 1300, False)]
)


def wires_touch_no_group(engine, browser, base):
    failures = []
    for view in VIEWS:
        got, _ = seen(browser, base, *view)
        pipeline, width, height, _ = view
        where = f"{engine} {pipeline} {width}x{height}"
        assert got["wires"] and got["groups"], f"{where}: no graph"
        for wire in got["wires"]:
            name = f"{where}: wire {wire['from']} to {wire['to']}"
            points = wire["points"]
            if wire["inside"]:
                failures.append(f"{name} is inside {wire['inside']} shapes of groups")
            for i, group in enumerate(got["groups"]):
                own = i in (wire["from"], wire["to"])
                # Its own groups it leaves and arrives at across their edge, and turns 4px off.
                clear = points[12:-12] if own else points
                by = 3.5 if own else 5
                hit = [p for p in clear if not outside(p, group["whole"], by)]
                # Pieces that lead straight on or off its own group's side are no turn yet.
                ends = (points[0][1], points[-1][1])
                hit = [p for p in hit if not (own and min(abs(p[1] - y) for y in ends) < 0.1)]
                if hit:
                    failures.append(f"{name} comes too near {group['name']!r} at {hit[0]}")
                inside = [p for p in points[1:-1] if not outside(p, group["whole"], -0.6)]
                if inside:
                    failures.append(f"{name} runs over {group['name']!r} at {inside[0]}")
            tip = wire["arrow"][2]
            arrived = got["groups"][wire["to"]]["parts"]["frame"]
            if abs(tip - arrived[0]) > 0.6 or not arrived[1] < wire["arrow"][1] < arrived[3]:
                failures.append(f"{name}: its arrow at {wire['arrow']} is not on {arrived}")
    assert not failures, "\n".join(failures[:20])


def painted_wires_stay_out_of_groups(engine, browser, base):
    failures = []
    for pipeline, width, height in [("soundslurp", 1857, 900), ("soundslurp", 1440, 900),
                                    ("soundslurp", 390, 844), ("tangle", 1440, 900),
                                    ("dense", 1440, 900)]:
        how = phone() if width < 640 else {"device_scale_factor": 1}
        page = opened(browser, base, pipeline, width, height, **how)
        boxes = [box for group in measured(page)["groups"] for box in group["parts"].values()]
        page.add_style_tag(content=".pcb-edge.off { visibility: hidden }")
        page.evaluate("() => document.getAnimations().forEach(a => a.cancel())")
        shown = picture(page)
        page.evaluate("graph => document.querySelectorAll(`${graph} .pcb-edge`).forEach(e => e.classList.add('off'))", GRAPH)
        got = page.evaluate(DIFFERENCE, [picture(page), shown, boxes, how["device_scale_factor"]])
        where = f"{engine} {pipeline} {width}x{height}"
        if got["changed"] < 200:
            failures.append(f"{where}: the wires paint only {got['changed']} pixels")
        if got["inside"]:
            failures.append(f"{where}: a wire is painted over a group at {got['inside']}")
        page.context.close()
    assert not failures, "\n".join(failures)


def wires_run_like_a_boards(engine, browser, base):
    """Across, up and down, turning by one length of 45 degrees, never side by side too close."""
    failures = []
    for view in VIEWS:
        wires = seen(browser, base, *view)[0]["wires"]
        pipeline, width, height, _ = view
        where = f"{engine} {pipeline} {width}x{height}"
        cuts, straights = set(), []
        for w, wire in enumerate(wires):
            for (x1, y1), (x2, y2) in zip(wire["corners"], wire["corners"][1:]):
                across, down = abs(x2 - x1), abs(y2 - y1)
                if across > 0.05 and down > 0.05:
                    cuts.add((round(across, 1), round(down, 1)))
                elif across > 0.05:
                    straights.append(("across", y1, min(x1, x2), max(x1, x2), w))
                else:
                    straights.append(("down", x1, min(y1, y2), max(y1, y2), w))
        if len(cuts) > 1 or any(a != b for a, b in cuts):
            failures.append(f"{where}: turns of {cuts}")
        for i, a in enumerate(straights):
            for b in straights[i + 1:]:
                beside = min(a[3], b[3]) - max(a[2], b[2])
                if a[4] != b[4] and a[0] == b[0] and abs(a[1] - b[1]) < 6 and beside > 0.1:
                    failures.append(f"{where}: wires side by side at {a[1]} and {b[1]}")
    assert not failures, "\n".join(failures[:20])


def titles_stay_inside_their_outline(engine, browser, base):
    """Measured from the letters as painted, not from their boxes."""
    failures = []
    views = [("soundslurp", *size, scale, scheme) for size in DESKTOPS[:2] for scale in [1, 2]
             for scheme in SCHEMES]
    # A page zoomed in: Chromium rounds letters' widths to other pixels there.
    views += [("soundslurp", 1440, 900, 1.1, "dark"), ("soundslurp", 1440, 900, 1.25, "dark"),
              ("tangle", 1857, 900, 2, "light"), ("dense", 1440, 900, 2, "dark"),
              ("soundslurp", 390, 844, 2, "dark"), ("tangle", 390, 844, 2, "light")]
    for pipeline, width, height, scale, scheme in views:
        how = {"color_scheme": scheme, "device_scale_factor": scale, "has_touch": width < 640}
        page = opened(browser, base, pipeline, width, height, **how)
        groups = measured(page)["groups"]
        # The letters alone, in a color nothing else has.
        page.add_style_tag(content="""
            .graph-view svg * { visibility: hidden; animation: none !important }
            .graph-view svg .group-label { visibility: visible; fill: #ff00ff !important }""")
        shown = [i for i, group in enumerate(groups)
                 if group["name"] and group["parts"]["title"][3] <= height - 60]
        for i, got in zip(shown, page.evaluate(LETTERS, [GRAPH, picture(page), shown, scale])):
            group = groups[i]
            where = f"{engine} {pipeline} {width}x{height} at {scale} {scheme}: {group['name']!r}"
            if got["ink"] < 20:
                failures.append(f"{where} is not painted")
                continue
            if got["least"] < 3:
                failures.append(f"{where}: {got['least']:.1f}px from its outline at {got['where']}")
            left, top, right, bottom = got["letters"]
            outline = group["parts"]["title"]
            room = [left - outline[0], top - outline[1], outline[2] - right,
                    group["parts"]["frame"][1] + 8 - bottom]
            if min(room) < 4:
                failures.append(f"{where}: its letters have {room} around them")
        assert len(shown) >= (1 if width < 640 else 4), f"{len(shown)} titles at {width}x{height}"
        page.context.close()
    assert not failures, "\n".join(failures)


def names_stay_inside_their_frames(engine, browser, base):
    failures = []
    for pipeline, width, height, scale in [
        ("soundslurp", 1857, 900, 1), ("soundslurp", 1857, 900, 1.1),
        ("soundslurp", 1857, 900, 1.25), ("soundslurp", 1857, 900, 2),
        ("tangle", 2560, 1300, 1), ("tangle", 2560, 1300, 1.5), ("tangle", 390, 844, 2),
    ]:
        page = opened(browser, base, pipeline, width, height, device_scale_factor=scale,
                      has_touch=width < 640)
        names = 0
        for group in measured(page)["groups"]:
            left, _, right, _ = group["parts"]["frame"]
            for name, (start, _, end, _) in group["names"]:
                names += 1
                # The frame is 10px thick, 8px on a touch screen.
                if start < left + 14 or end > right - 14:
                    failures.append(
                        f"{engine} {pipeline} {width}px at {scale}: {name} from {start} to {end}"
                        f" in a frame from {left} to {right}")
        assert names, f"{pipeline} at {width}px shows no names"
        page.context.close()
    assert not failures, "\n".join(failures[:20])


TYPE = """(graph) => {
    const look = (e) => { const s = getComputedStyle(e);
        return [s.fontFamily.split(',')[0].replaceAll('"', ''), parseFloat(s.fontSize), +s.fontWeight, s.fill]; };
    const all = (what) => [...new Set([...document.querySelectorAll(`${graph} ${what}`)].map((e) => JSON.stringify(look(e))))].map((s) => JSON.parse(s));
    const root = getComputedStyle(document.documentElement);
    const face = (name) => root.getPropertyValue(name).split(',')[0].replaceAll('"', '').trim();
    return {titles: all('.group-label'), names: all('.task-name'), ground: getComputedStyle(document.body).backgroundColor,
        words: face('--font'), code: face('--mono'),
        loaded: [...document.fonts].filter((f) => f.status === 'loaded').map((f) => f.family.replaceAll('"', ''))};
}"""


def brightness(color):
    """A color's relative luminance, as WCAG has it."""
    parts = [float(v) / 255 for v in re.findall(r"[\d.]+", color)[:3]]
    red, green, blue = (v / 12.92 if v <= 0.04045 else ((v + 0.055) / 1.055) ** 2.4 for v in parts)
    return 0.2126 * red + 0.7152 * green + 0.0722 * blue


def titles_are_words_and_names_are_code(engine, browser, base):
    for scheme in SCHEMES:
        for width, height in [(1857, 900), (390, 844)]:
            page = opened(browser, base, "soundslurp", width, height, color_scheme=scheme)
            got = page.evaluate(TYPE, GRAPH)
            where = f"{engine} {scheme} {width}px"
            assert (got["words"], got["code"]) == ("TikTok Sans", "Iosevka SS04"), got
            assert {"TikTok Sans", "Iosevka SS04"} <= set(got["loaded"]), f"{where}: {got}"
            [(font, size, weight, fill)] = got["titles"]
            assert font == got["words"], f"{where}: titles in {font}"
            assert 14 <= size <= 16 and weight >= 600, f"{where}: titles {size}px, {weight}"
            light, dark = sorted([brightness(fill), brightness(got["ground"])], reverse=True)
            contrast = (light + 0.05) / (dark + 0.05)
            assert contrast >= 7, f"{where}: titles stand out {contrast:.1f} to 1"
            assert got["names"] or width < 700, f"{where} shows no names"
            assert {name[0] for name in got["names"]} <= {got["code"]}, f"{where}: {got['names']}"
            assert all(name[1] >= 12 for name in got["names"]), f"{where}: {got['names']}"
            page.context.close()


def hexed(color):
    return tuple(int(color[i:i + 2], 16) for i in (1, 3, 5))


def alike(a, b, by=4):
    return all(abs(x - y) <= by for x, y in zip(a, b))


def outlines_are_one_crisp_line(engine, browser, base):
    """Across the top and down the left of a title: one pixel of the group's color, ground around it. It
    ends on the raised tab, its color all the way."""
    colors = {name: hexed(color) for name, _, color, _ in SOUNDSLURP}
    for width, height in DESKTOPS[:2]:
        page = opened(browser, base, "soundslurp", width, height, color_scheme="dark")
        groups = [g for g in measured(page)["groups"] if g["name"] in colors]
        png = picture(page)
        for group in groups:
            left, top, right, _ = group["parts"]["title"]
            frame = group["parts"]["frame"]
            over = [[left + 30, top + dy + 0.5] for dy in (-1, 0, 1)]
            beside = [[left + dx + 0.5, top + 12] for dx in (-1, 0, 1)]
            # Down its slope, to the pixel over the tab's corner.
            corner = [right - 1, frame[1] - 0.5]
            slope = [[corner[0] - back, corner[1] - back] for back in range(0, 14)]
            got = page.evaluate(COLORS, [png, over + beside + slope, 1])
            want = colors[group["name"]]
            for line in (got[:3], got[3:6]):
                lit = [alike(color, want, 40) for color in line]
                dark = [alike(color, (0, 0, 0), 60) for color in line]
                assert lit.count(True) == 1 and dark.count(True) == 2, (
                    f"{group['name']} at {width}px: its outline is {line}, not a line of {want}")
            faint = [color for color in got[6:] if max(color) < 0.7 * max(want)]
            assert not faint, f"{group['name']}: its slope to its tab fades to {faint}"
        page.context.close()


def every_task_is_there_to_click_on_a_desktop(engine, browser, base):
    failures = []
    for width, height in DESKTOPS:
        page = opened(browser, base, "soundslurp", width, height)
        got = measured(page)
        where = f"{engine} {width}x{height}"
        cells = [cell for group in got["groups"] for cell in group["cells"]]
        rows = [row for group in got["groups"] for row in group["rows"]]
        tiny = sum(len(group["dense"]) for group in got["groups"])
        if len(cells) + len(rows) != 609 or tiny:
            failures.append(f"{where}: {len(cells)} squares, {len(rows)} names, {tiny} tiny ones")
        small = [c for c in cells if abs(c[2] - c[0] - 24) > 0.05 or abs(c[3] - c[1] - 24) > 0.05]
        small += [r for r in rows if r[2] - r[0] < 24 or r[3] - r[1] < 23.95]
        if small:
            failures.append(f"{where}: {len(small)} of them are not 24px: {small[0]}")
        links = page.evaluate("graph => new Set([...document.querySelectorAll(`${graph} a[href^='/task/']`)].map(a => a.href)).size", GRAPH)
        if links != 609:
            failures.append(f"{where}: links to {links} tasks")
        left, top, right, bottom = got["svg"]
        seen = got["clear"] - top
        most = seen if height == 900 else seen * 1.2
        if right > width or left < 0 or bottom - top > most or max(got["scrolls"]) > 0:
            failures.append(f"{where}: {got['svg']} in {got['main']}, of which {seen}px show")
        page.context.close()
    assert not failures, "\n".join(failures)


def large_groups_are_closest_to_what_they_need(engine, browser, base):
    for width, height in DESKTOPS:
        page = opened(browser, base, "soundslurp", width, height)
        groups = {group["name"]: group["parts"]["frame"] for group in measured(page)["groups"]}
        build = groups["build"][2]
        large = max(groups[name][0] - build for name in LARGE)
        small = min(groups[name][0] - build for name in SMALL)
        assert 0 < large < small, (
            f"{engine} {width}px: large ones {large}px from build, small ones {small}px")
        page.context.close()


# What a pointer finds at each of `points`: the task its link is of, or null.
UNDER = """(points) => points.map(([x, y]) => {
    const on = document.elementFromPoint(x, y)?.closest('a');
    return on && (on.dataset.taskIdx ?? on.getAttribute('href'));
})"""


def squares_leave_no_dead_pixel(engine, browser, base):
    """A pointer moved over the squares, a pixel at a time across and down, is on a task all along, and
    on the next one from the middle of the gap."""
    for width, height in DESKTOPS:
        page = opened(browser, base, "soundslurp", width, height)
        for group in measured(page)["groups"]:
            cells = group["cells"]
            if not cells or cells[0][3] > height - 70:
                continue
            where = f"{engine} {width}px {group['name']}"
            left, top, *_ = cells[0]
            across = [c for c in cells if abs(c[1] - top) < 0.1]
            down = [c for c in cells if abs(c[0] - left) < 0.1 and c[3] < height - 60]
            for line, axis in [(across, 0), (down, 1)]:
                n = int(line[-1][axis + 2] - line[0][axis])
                # From the pixel before the first to the one after the last.
                along = [line[0][axis] - 0.5 + i for i in range(n + 2)]
                still = (top if axis == 0 else left) + 12
                points = [[at, still] if axis == 0 else [still, at] for at in along]
                found = page.evaluate(UNDER, points)
                dead = [p for p, task in zip(points, found) if task is None]
                assert not dead, f"{where}: nothing to click at {dead[:5]}"
                order = list(dict.fromkeys(found))
                assert len(order) == len(line), f"{where}: {len(order)} tasks in {len(line)} squares"
                for i, cell in enumerate(line[1:], 1):
                    middle = cell[axis] - 1
                    first = along[found.index(order[i])]
                    assert abs(first - middle) <= 1, f"{where}: a task from {first}, not {middle}"
        page.context.close()

    # A click in a gap opens the task on its side of the middle.
    page = opened(browser, base, "soundslurp", 1440, 900)
    group = next(g for g in measured(page)["groups"] if g["name"] == "soundscrape parsing")
    [gap] = page.evaluate(UNDER, [[group["cells"][1][0] - 0.5, group["cells"][1][1] + 12]])
    href = page.locator(f"{GRAPH} a[data-task-idx='{gap}']").get_attribute("href")
    page.mouse.click(group["cells"][1][0] - 0.5, group["cells"][1][1] + 12)
    page.wait_for_url(f"**{href}")
    page.context.close()


def whitened(color, by=0.22):
    return tuple(round(v + (255 - v) * by) for v in color)


def hover_lights_a_group_whole(engine, browser, base):
    """A group too small to click in, wherever the pointer is on it."""
    failures = []
    for scheme, ground in [("dark", (0, 0, 0)), ("light", (255, 255, 255))]:
        page = opened(browser, base, "dense", 1440, 900, color_scheme=scheme)
        group = next(g for g in measured(page)["groups"] if g["name"] == "unit tests")
        assert len(group["dense"]) == 3000 and not group["cells"], "it has squares to click"
        left, top, right, bottom = group["parts"]["frame"]
        title = group["parts"]["title"]
        text = group["parts"]["text"]
        middle = (top + bottom) / 2
        # In its frame's four sides and both tabs, beside its title's text, and in three of its tasks.
        spots = {
            "left side": ([left + 4, middle], hexed("#3fb950")),
            "right side": ([right - 4, middle], hexed("#3fb950")),
            "top side": ([left + 60, top + 8 + 5], hexed("#3fb950")),
            "bottom side": ([right - 60, bottom - 8 - 5], hexed("#3fb950")),
            "raised tab": ([right - 20, top + 4], hexed("#3fb950")),
            "dropped tab": ([left + 20, bottom - 3], hexed("#3fb950")),
            "title": ([text[2] + 5, title[1] + 12], ground),
        }
        for i in (0, 1500, 2990):
            l, t, r, b = group["dense"][i]
            spots[f"task {i}"] = ([(l + r) / 2, (t + b) / 2], FILLS["pass"])
        points = [point for point, _ in spots.values()]
        colors = [color for _, color in spots.values()]
        where = f"{engine} {scheme}"

        def look():
            return page.evaluate(COLORS, [picture(page), points, 1])

        def held(state, want):
            for spot, got, wanted in zip(spots, look(), want):
                if not alike(got, wanted):
                    failures.append(f"{where} {state}: its {spot} is {got}, not {wanted}")

        page.mouse.move(2, 2)
        held("at rest", colors)
        for spot, (point, _) in spots.items():
            page.mouse.move(*point)
            held(f"hovered at its {spot}", [whitened(color) for color in colors])
        page.mouse.down()
        held("pressed", [(255, 255, 255)] * len(colors))
        # The title is there to read on the white, in black.
        [fill] = page.evaluate("graph => [getComputedStyle(document.querySelector(`${graph} .dense .group-label`)).fill]", GRAPH)
        if fill != "rgb(0, 0, 0)":
            failures.append(f"{where} pressed: its title is {fill}")
        # Let go off it, it opens nothing, but fades back.
        page.mouse.move(2, 2)
        page.mouse.up()
        fades = page.evaluate("""graph => document.querySelector(`${graph} .dense`)
            .getAnimations({subtree: true}).filter(a => a.animationName.startsWith('released'))
            .filter(a => a.effect.target.tagName !== 'g')
            .map(a => [a.effect.target.getAttribute('class'), a.effect.getTiming().duration, a.effect.getKeyframes()[0].easing])""", GRAPH)
        if sorted(fades) != [["dense-hit", 420, "ease-out"], ["group-label", 420, "ease-out"]]:
            failures.append(f"{where} released: it fades by {fades}")
        page.wait_for_timeout(600)
        held("after", colors)
        page.context.close()
    assert not failures, "\n".join(failures[:20])


def hover_lights_only_the_frame_around_squares(engine, browser, base):
    page = opened(browser, base, "soundslurp", 1440, 900, color_scheme="dark")
    group = next(g for g in measured(page)["groups"] if g["name"] == "soundscrape parsing")
    left, top, right, bottom = group["parts"]["frame"]
    cell = group["cells"][20]
    points = [[left + 4, (top + bottom) / 2], [right - 20, top + 4],
              [group["parts"]["text"][2] + 5, group["parts"]["title"][1] + 12],
              [cell[0] + 12, cell[1] + 12]]
    rest = [hexed("#ec4899"), hexed("#ec4899"), (0, 0, 0), FILLS["pass"]]

    def held(state, want):
        got = page.evaluate(COLORS, [picture(page), points, 1])
        assert all(map(alike, got, want)), f"{engine} {state}: {got}, not {want}"

    held("at rest", rest)
    for at in points[:3]:
        page.mouse.move(*at)
        held("hovered", [whitened(color) for color in rest[:3]] + rest[3:])
    page.mouse.down()
    held("pressed", [(255, 255, 255)] * 3 + rest[3:])
    page.mouse.move(2, 2)
    page.mouse.up()
    page.context.close()


def groups_list_their_tasks(engine, browser, base):
    """A click anywhere on a group too small to click in, on any other's frame or title, or Enter on it."""
    listed = "() => document.querySelectorAll('.popup:not([hidden]) a, .popup:not([hidden]) [title]').length"
    page = opened(browser, base, "dense", 1440, 900)
    groups = {group["name"]: group for group in measured(page)["groups"]}
    l, t, r, b = groups["unit tests"]["dense"][1234]
    frame = groups["network"]["parts"]["frame"]
    title = groups["publish"]["parts"]["text"]
    for name, at, tasks in [
        ("unit tests", [(l + r) / 2, (t + b) / 2], 3000),
        ("network", [frame[0] + 4, (frame[1] + frame[3]) / 2], 40),
        ("publish", [title[0] + 5, title[1] + 8], 3),
    ]:
        page.mouse.click(*at)
        page.wait_for_selector(".popup:not([hidden])")
        assert page.evaluate(listed) == tasks, f"{engine} {name}: {page.evaluate(listed)} listed"
        page.keyboard.press("Escape")
        page.wait_for_selector(".popup", state="hidden")
        page.locator(f"{GRAPH} .group-bar[aria-label^='{name}']").focus()
        page.keyboard.press("Enter")
        page.wait_for_selector(".popup:not([hidden])")
        assert page.evaluate(listed) == tasks, f"{engine} {name} by Enter"
        page.keyboard.press("Escape")
    page.context.close()


LOOKS = """(graph) => {
    const looks = (what) => [...document.querySelectorAll(`${graph} ${what}`)].map((e) => {
        const s = getComputedStyle(e);
        return {task: e.dataset.taskIdx ?? e.closest('[data-task-idx]')?.dataset.taskIdx, state: e.classList[1],
            fill: s.fill, stroke: s.stroke, opacity: +s.opacity};
    });
    return {cells: looks('.task-cell'), dense: looks('.task-dense'), names: looks('.task-name'),
        rows: [...document.querySelectorAll(`${graph} .task-row`)].map((e) => [e.dataset.taskIdx, +getComputedStyle(e).opacity]),
        wires: [...document.querySelectorAll(`${graph} .pcb-edge`)].map((e) => [e.getAttribute('class'), +getComputedStyle(e).opacity, e.dataset.dst])};
}"""


def hovered_task_shows_what_it_needs(engine, browser, base):
    page = opened(browser, base, "soundslurp", 1440, 900)
    group = next(g for g in measured(page)["groups"] if g["name"] == "api")
    cell = group["cells"][3]
    page.mouse.move(cell[0] + 12, cell[1] + 12)
    page.wait_for_selector(f"{GRAPH}.has-hover")
    got = page.evaluate(LOOKS, GRAPH)
    lit = [c for c in got["cells"] if c["opacity"] == 1]
    dim = {c["opacity"] for c in got["cells"] if c["opacity"] != 1}
    assert len(lit) == 1 and dim == {0.72}, f"{engine}: {len(lit)} lit, others at {dim}"
    wires = [w for w in got["wires"] if "active" in w[0]]
    assert [(w[1], w[2]) for w in wires] == [(1, "2")], f"{engine}: {got['wires']}"
    assert min(w[1] for w in got["wires"]) >= 0.4, f"{engine}: wires faded to {got['wires']}"
    # Frames and titles stay as they were.
    faded = page.evaluate("graph => [...document.querySelectorAll(`${graph} .graph-group, ${graph} .group-bar`)].filter(e => getComputedStyle(e).opacity != 1).length", GRAPH)
    assert not faded, f"{engine}: {faded} groups fade"
    page.mouse.move(2, 2)
    page.wait_for_selector(f"{GRAPH}:not(.has-hover)")
    got = page.evaluate(LOOKS, GRAPH)
    assert {c["opacity"] for c in got["cells"]} == {1}, f"{engine}: tasks stay dim"
    page.context.close()


def tasks_are_solid_fills_of_their_state(engine, browser, base):
    for scheme in SCHEMES:
        for pipeline, width in [("tangle", 1440), ("dense", 1440), ("tangle", 390)]:
            page = opened(browser, base, pipeline, width, 900, color_scheme=scheme)
            got = page.evaluate(LOOKS, GRAPH)
            looks = got["cells"] + got["dense"] + got["names"]
            assert looks, f"{pipeline} shows no tasks"
            for look in looks:
                want = "rgb({}, {}, {})".format(*FILLS[look["state"]])
                assert look["fill"] == want and look["stroke"] == "none", f"{engine} {scheme}: {look}"
            page.context.close()


def a_phone_shows_one_column(engine, browser, base):
    failures = []
    for pipeline in ["soundslurp", "tangle", "dense"]:
        for width, height in PHONES:
            got, _ = seen(browser, base, pipeline, width, height, True)
            where = f"{engine} {pipeline} {width}px"
            boxes = [group["whole"] for group in got["groups"]]
            if len({round(box[0]) for box in boxes}) != 1:
                failures.append(f"{where}: groups start at {[box[0] for box in boxes]}")
            down = sorted(boxes, key=lambda box: box[1])
            if any(above[3] > below[1] for above, below in zip(down, down[1:])):
                failures.append(f"{where}: groups overlap: {down}")
            if pipeline != "tangle":
                first = min(got["groups"], key=lambda group: group["whole"][1])
                if first["name"] != "build":
                    failures.append(f"{where}: {first['name']} is on top")
                if max(box[2] for box in boxes) > width or got["scrolls"][0] > 0:
                    failures.append(f"{where}: {max(box[2] for box in boxes)}px wide")
            if got["scrolls"][1] > 0:
                failures.append(f"{where}: the page scrolls sideways")
            for group in got["groups"]:
                for l, t, r, b in group["cells"] + group["rows"]:
                    if r - l < 43.95 or b - t < 43.95:
                        failures.append(f"{where}: a task of {group['name']} takes {r - l} by {b - t}")
                if 0 < len(group["dense"]) < 24:
                    failures.append(f"{where}: {group['name']} has too few tasks to be so small")

    # Taps: a task opens, a group too small to tap in lists its tasks.
    page = opened(browser, base, "soundslurp", 390, 844, **phone())
    page.locator(f"{GRAPH} .group-bar.dense").first.scroll_into_view_if_needed()
    page.wait_for_timeout(100)
    group = next(g for g in measured(page)["groups"] if g["dense"])
    shown = next(b for b in group["dense"] if 130 < b[1] and b[3] < 700)
    page.touchscreen.tap((shown[0] + shown[2]) / 2, (shown[1] + shown[3]) / 2)
    page.wait_for_selector(".popup:not([hidden])")
    page.context.close()
    page = opened(browser, base, "soundslurp", 390, 844, **phone())
    row = page.locator(f"{GRAPH} a[href^='/task/']").first
    href = row.get_attribute("href")
    row.tap()
    page.wait_for_url(f"**{href}")
    page.context.close()
    assert not failures, "\n".join(failures[:20])


def resized_it_is_as_opened_there(engine, browser, base):
    """At any size the graph is the one a page opened at that size shows, scrolled or not."""
    shape = "graph => { const s = document.querySelector(graph); return [s.getAttribute('viewBox'), s.innerHTML.length]; }"
    want = {}
    for size in [*DESKTOPS, (390, 844)]:
        page = opened(browser, base, "soundslurp", *size)
        want[size] = page.evaluate(shape, GRAPH)
        page.context.close()
    page = opened(browser, base, "soundslurp", 1857, 900)
    for size in [(1280, 800), (390, 844), (1440, 900), (1857, 900), (1280, 800)]:
        page.set_viewport_size({"width": size[0], "height": size[1]})
        page.wait_for_function(
            "([graph, box]) => document.querySelector(graph).getAttribute('viewBox') === box",
            arg=[GRAPH, want[size][0]], timeout=5_000)
        assert page.evaluate(shape, GRAPH) == want[size], f"another graph at {size}"
        # Scrolled, then resized to the same size, it stays.
        page.evaluate("graph => document.querySelector(graph).closest('main').scrollTo(0, 90)", GRAPH)
        page.evaluate("() => window.dispatchEvent(new Event('resize'))")
        page.wait_for_timeout(300)
        assert page.evaluate(shape, GRAPH) == want[size], f"another graph once scrolled at {size}"
    page.context.close()


# How long hovering a task takes, to the frame that shows it: the graph is drawn again each time.
HOVER = """async (graph) => {
    const links = [...document.querySelectorAll(`${graph} a[data-task-idx]`)].slice(100, 112);
    const times = [];
    for (const {dataset: {taskIdx}} of links) {
        const link = document.querySelector(`${graph} a[data-task-idx="${taskIdx}"]`);
        const from = performance.now();
        link.firstElementChild.dispatchEvent(new MouseEvent('mouseover', {bubbles: true}));
        await new Promise((done) => requestAnimationFrame(() => setTimeout(done)));
        times.push(performance.now() - from);
    }
    return times.sort((a, b) => a - b)[Math.floor(times.length / 2)];
}"""


def hovering_keeps_up(engine, browser, base):
    """soundslurp's 609 tasks: a tenth of a second is what still reads as at once."""
    page = opened(browser, base, "soundslurp", 1440, 900)
    took = page.evaluate(HOVER, GRAPH)
    print(f"  hovering a task takes {took:.0f} ms")
    assert took < 100, f"hovering a task takes {took:.0f} ms"
    page.context.close()


def nothing_complains(engine, browser, base):
    for view in VIEWS:
        _, said = seen(browser, base, *view)
        assert not said, f"{engine} {view}: {said}"


runs = {"soundslurp": RUN, "dense": RUN, "tangle": RUN}

BOTH = ["chromium", "webkit"]
# What runs side by side, each in a process and a browser of its own: the first few look at the same
# pages, opened once.
JOBS = [
    ([titles_stay_inside_their_outline], BOTH),
    ([wires_touch_no_group, wires_run_like_a_boards, a_phone_shows_one_column, nothing_complains], BOTH),
    ([painted_wires_stay_out_of_groups], BOTH),
    ([names_stay_inside_their_frames, titles_are_words_and_names_are_code], BOTH),
    ([every_task_is_there_to_click_on_a_desktop, large_groups_are_closest_to_what_they_need], BOTH),
    ([squares_leave_no_dead_pixel], BOTH),
    ([hover_lights_a_group_whole], BOTH),
    ([hover_lights_only_the_frame_around_squares, groups_list_their_tasks], BOTH),
    ([hovered_task_shows_what_it_needs, tasks_are_solid_fills_of_their_state], BOTH),
    ([outlines_are_one_crisp_line, resized_it_is_as_opened_there], ["chromium"]),
]


def do(names, engine, base, run):
    """Runs these tests in a browser of their own: what each came to, None when it passed."""
    from playwright.sync_api import sync_playwright

    runs["soundslurp"] = run
    came_to = []
    with sync_playwright() as playwright:
        sandbox = ["--no-sandbox", "--disable-dev-shm-usage"]
        browser = getattr(playwright, engine).launch(args=sandbox if engine == "chromium" else [])
        for name in names:
            started = time.monotonic()
            try:
                globals()[name](engine, browser, base)
                error = None
            except AssertionError as assertion:
                error = str(assertion) or repr(assertion)
            except Exception:
                error = traceback.format_exc()
            came_to.append((name, engine, time.monotonic() - started, error))
        browser.close()
    return came_to


def main():
    shell.require_fresh_dist()
    if len(sys.argv) > 1:
        with open(sys.argv[1]) as file:
            real = json.load(file)
        runs["soundslurp"] = real["runs"][0][0]
        shell.PIPELINES["soundslurp"] = json.dumps({"Snapshot": {"Pipeline": real}}).encode()
    else:
        shell.PIPELINES["soundslurp"] = soundslurp()
    shell.PIPELINES["dense"] = dense()
    shell.PIPELINES["tangle"] = tangle()
    # Pages are left while they still load, which the server would report.
    shell.ThreadingHTTPServer.handle_error = lambda *_: None
    server, base = shell.start_server()
    failed = 0
    try:
        with ProcessPoolExecutor(6, multiprocessing.get_context("spawn")) as pool:
            jobs = [
                pool.submit(do, [test.__name__ for test in tests], engine, base, runs["soundslurp"])
                for tests, engines in JOBS
                for engine in engines
            ]
            for job in as_completed(jobs):
                for name, engine, took, error in job.result():
                    failed += error is not None
                    print(f"{'FAIL' if error else 'PASS'} {name} in {engine}, {took:.1f} s", flush=True)
                    if error:
                        print(error, flush=True)
        # Alone, so nothing else holds the processor.
        [(name, engine, _, error)] = do(["hovering_keeps_up"], "chromium", base, runs["soundslurp"])
        print(f"{'FAIL' if error else 'PASS'} {name} in {engine}" + (f"\n{error}" if error else ""))
        failed += error is not None
    finally:
        server.shutdown()
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
