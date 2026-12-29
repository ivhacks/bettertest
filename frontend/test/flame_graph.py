#!/usr/bin/env python3
"""The run page's two views, Graph and Timeline, in Chromium:

- a run's results open on the graph, with Graph marked as the current tab;
- Timeline shows one row per worker that ran tasks of the run, named by the hostname that worker
  gave, or by its url while that is unknown, on backgrounds that alternate; each task is a bar
  from when it started, as long as it took, on the run's wall clock;
- tasks a worker ran at the same time stack in separate sub-lanes of its row, so no two bars of a
  row overlap, and tasks that do not overlap share a lane;
- the longest task has the longest bar;
- tasks that never ran on a worker have no bar and no row; a note counts them;
- every bar is a link to its task, at least 24px tall (44px at a phone's width), filled with its
  state's color from the 7-status palette;
- Graph brings the graph back;
- both tabs are at least 24px tall (44px at a phone's width), and the page never scrolls sideways
  at 320, 390 and 1440px.

Screenshots of the timeline go to the directory named by argv, if any.
"""

import sys

import run_page
import shell

SHOTS = sys.argv[1] if len(sys.argv) > 1 else None

A = "http://127.0.0.1:17358"
B = "http://192.168.8.220:7358"
C = "http://192.168.8.138:7358"
FILLS = {"pass": "rgb(40, 141, 96)", "fail": "rgb(241, 62, 28)"}


def timed():
    """bettertest's own 31 tasks on three workers. Each worker runs up to two tasks at once."""
    body = run_page.body()
    run = body["runs"][0]
    took = [4_000, 38_000, 2_100, 900, 71_000, 185_000, 64_000, 58_000, 96_000, 22_000, 19_000,
            25_000, 310_000, 3_000, 1_200, 1_500, 2_400, 41_000, 39_000, 44_000, 800, 12_000,
            9_000, 150_000, 11_000, 8_000, 121_000]
    workers = [A, B, A, C, B, A, B, A, A, B, B, A, A, B, A, B, B, A, A, B, A, B, A, A, B, A, B]
    free = {A: [1_000_000, 1_000_000], B: [1_000_000, 1_000_000], C: [1_000_000]}
    for t, task in enumerate(run["tasks"]):
        if t >= len(took):
            # Never ran on a worker.
            task.update(state="skipped", started=None, ended=None, worker=None)
            continue
        worker = workers[t]
        slot = min(range(len(free[worker])), key=lambda s: free[worker][s])
        start = free[worker][slot]
        free[worker][slot] = start + took[t] + 500
        task.update(started=start, ended=start + took[t], state="pass", worker=worker)
    run["tasks"][16].update(state="fail")
    run["state"] = "fail"
    groups = {}
    for t, name in enumerate(run_page.TASKS):
        groups[name] = "build" if t < 6 else "boot" if t < 13 else "artifacts" if t < 21 else "checks"
    body["pipeline"]["Ok"]["groups"] = {"build": "#3b82f6", "boot": "#22c55e", "artifacts": "#f59e0b", "checks": "#a855f7"}
    for task in body["pipeline"]["Ok"]["tasks"]:
        task["group"] = groups[task["name"]]
    body["runs"] = [run]
    return body, run


def worker(url, hostname):
    """A worker as the boss lists it: connected when it gave a hostname, down otherwise."""
    info = hostname and {"hostname": hostname, "arch": "x86_64", "version": "0.2.1", "labels": ["x86"], "capacity": 2}
    return {"url": url, "info": info, "since": 1_000, "problem": None if info else "gone", "tasks": [], "stats": None}


def named_elsewhere(page, base):
    """Opened first, before the tab's stream has said what workers are called, a task's page calls
    its worker by hostname once it has, in its header and in bettertest's lines; and so does the
    question before forgetting that worker."""
    page.goto(f"{base}/task/{shell.TASK}")
    page.wait_for_selector("header span.worker:text-is('on van')")
    assert page.locator(".log .bettertest").inner_text() == "van/start-container said 500"
    page.goto(f"{base}/workers")
    page.locator("tr.up button[aria-label=Forget]").first.click()
    assert page.locator(".window p").inner_text() == "van stops getting tasks."


def overlaps(a, b):
    return a["x"] < b["x"] + b["width"] - 0.5 and b["x"] < a["x"] + a["width"] - 0.5


def main():
    shell.require_fresh_dist()
    body, run = timed()
    shell.PIPELINES["selftest"] = shell.part("Pipeline", body)
    shell.WORKERS = shell.part("Workers", {"now": 10_000, "workers": [worker(A, "van"), worker(C, None), worker(B, "outpost-worker")]})
    body = shell.task_body(shell.TASK, "unit", "app")
    body.update(worker=A, lines=[{"stream": "bettertest", "line": f"{A}/start-container said 500"}])
    shell.TASKS[shell.TASK] = shell.snapshot(body)
    server, base = shell.start_server()
    from playwright.sync_api import sync_playwright

    ran = [t for t in run["tasks"] if t.get("worker")]
    failures = []
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(args=["--no-sandbox", "--disable-dev-shm-usage"])
        for width, height in ((1440, 900), (390, 844), (320, 640)):
            page = browser.new_page(viewport={"width": width, "height": height}, color_scheme="dark")
            page.goto(f"{base}/pipeline/selftest?run={run['id']}")
            page.wait_for_selector(".view-tabs")
            tabs = page.locator(".view-tab")
            if tabs.all_inner_texts() != ["Graph", "Timeline"]:
                failures.append(f"{width}px: tabs {tabs.all_inner_texts()}")
            if page.locator(".view-tab.current").inner_text() != "Graph":
                failures.append(f"{width}px: not the graph first")
            least = 44 if width <= 640 else 24
            for box in [t.bounding_box() for t in tabs.all()]:
                if box["height"] < least or box["width"] < 24:
                    failures.append(f"{width}px: tab {box['width']}x{box['height']}")
            page.get_by_role("tab", name="Timeline", exact=True).click()
            page.wait_for_selector(".timeline-view")
            if page.locator(".graph-view").count():
                failures.append(f"{width}px: the graph still shows beside the timeline")
            rows = page.locator(".timeline-row:not(.timeline-axis)")
            names = page.locator(".timeline-worker").all_inner_texts()
            if names != ["van", "outpost-worker", "192.168.8.138:7358"]:
                failures.append(f"{width}px: worker rows {names}")
            grounds = rows.evaluate_all("rs => rs.map(r => getComputedStyle(r).backgroundColor)")
            if len(grounds) != 3 or grounds[0] == grounds[1] or grounds[0] != grounds[2]:
                failures.append(f"{width}px: row backgrounds do not alternate: {grounds}")
            bars = page.locator(".timeline-bar")
            # Each bar's fill, which is as long as the task took; the link around it may be wider,
            # so a short task is still big enough to click.
            fills = page.evaluate("""() => [...document.querySelectorAll('.timeline-bar')].map(b => {
                const r = b.getBoundingClientRect();
                return { title: b.title, x: r.x, y: r.y, height: r.height, width: parseFloat(getComputedStyle(b, '::before').width) };
            })""")
            fill_of = {f["title"]: f for f in fills}
            if bars.count() != len(ran):
                failures.append(f"{width}px: {bars.count()} bars for {len(ran)} tasks that ran")
            for i in range(rows.count()):
                boxes = [fill_of[b.get_attribute("title")] for b in rows.nth(i).locator(".timeline-bar").all()]
                for j, a in enumerate(boxes):
                    for b in boxes[j + 1:]:
                        if overlaps(a, b) and min(a["x"] + a["width"], b["x"] + b["width"]) - max(a["x"], b["x"]) > 2.5 and a["y"] < b["y"] + b["height"] - 0.5 and b["y"] < a["y"] + a["height"] - 0.5:
                            failures.append(f"{width}px: row {i} has bars that overlap")
                lanes = {round(b["y"]) for b in boxes}
                if i < 2 and len(lanes) < 2:
                    failures.append(f"{width}px: row {i} ran tasks at once but uses {len(lanes)} lane(s)")
                if i == 2 and len(lanes) != 1:
                    failures.append(f"{width}px: row 2 ran one task but uses {len(lanes)} lanes")
            widths = {f["title"].split(" ")[0]: f["width"] for f in fills}
            if abs(widths["intern"] - max(widths.values())) > 1:
                failures.append(f"{width}px: intern, the longest, is not the longest bar")
            for b in bars.all():
                box = b.bounding_box()
                if box["height"] < least:
                    failures.append(f"{width}px: bar {b.get_attribute('title')} is {box['height']}px tall")
            # A short task's link takes the free time around it in its lane, up to halfway to its
            # neighbours, so the links of a lane meet and none covers another. A lane too crowded
            # for that leaves a link narrower than 24px (44px on a phone), but it still owns its
            # own middle unless that is under a pixel or two, where a click lands on the neighbour.
            lanes = page.evaluate("""() => [...document.querySelectorAll('.timeline-row:not(.timeline-axis) .timeline-track')].flatMap(track => {
                const lanes = {};
                for (const b of track.querySelectorAll('.timeline-bar')) (lanes[b.style.getPropertyValue('--slot')] ||= []).push(b);
                return Object.values(lanes).map(bars => bars.map(b => {
                    const r = b.getBoundingClientRect();
                    const e = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2);
                    return { title: b.title, x: r.x, right: r.right, width: r.width, owns: !!e && (e === b || b.contains(e)) };
                }).sort((a, b) => a.x - b.x));
            })""")
            for lane in lanes:
                for a, b in zip(lane, lane[1:]):
                    if abs(b["x"] - a["right"]) > 0.6:
                        failures.append(f"{width}px: {a['title']} and {b['title']} do not meet: {a['right']} then {b['x']}")
                for b in lane:
                    if not b["owns"] and b["width"] >= 3:
                        failures.append(f"{width}px: bar {b['title']} ({b['width']}px) is covered by another bar")
            for b in bars.all():
                if not (b.get_attribute("href") or "").startswith("/task/"):
                    failures.append(f"{width}px: bar {b.get_attribute('title')} is not a link to its task")
            fill = bars.first.evaluate("b => getComputedStyle(b, '::before').backgroundColor")
            if fill not in FILLS.values():
                failures.append(f"{width}px: bar fill {fill}")
            failed = page.locator(".timeline-bar.fail").evaluate_all("bs => bs.map(b => getComputedStyle(b, '::before').backgroundColor)")
            if failed != [FILLS["fail"]]:
                failures.append(f"{width}px: failed bar fill {failed}")
            unrun = len(run["tasks"]) - len(ran)
            note = page.locator(".timeline-note").inner_text() if page.locator(".timeline-note").count() else ""
            if note != f"{unrun} tasks did not run on a worker.":
                failures.append(f"{width}px: note {note!r}")
            if page.evaluate("document.documentElement.scrollWidth > innerWidth"):
                failures.append(f"{width}px: scrolls sideways")
            if SHOTS and width in (1440, 390):
                page.screenshot(path=f"{SHOTS}/timeline-{'desktop' if width == 1440 else 'phone'}.png", full_page=True)
            # A bar opens its task, as the graph's tasks do.
            intern = page.locator(".timeline-bar", has_text="intern")
            href = intern.get_attribute("href")
            bars = intern
            bars.click()
            page.wait_for_url(f"**{href}")
            page.goto(f"{base}/pipeline/selftest?run={run['id']}")
            page.get_by_role("tab", name="Timeline", exact=True).click()
            page.get_by_role("tab", name="Graph", exact=True).click()
            page.wait_for_selector(".graph-view")
            if page.locator(".timeline-view").count():
                failures.append(f"{width}px: the timeline stays after Graph")
            if width == 1440:
                named_elsewhere(page, base)
            page.close()
        browser.close()
    server.shutdown()
    for failure in failures:
        print("FAIL", failure)
    print("timeline:", "failed" if failures else "passed")
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
