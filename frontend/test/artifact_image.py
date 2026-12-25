#!/usr/bin/env python3
"""The pipeline page reads an artifact image from the real boss.

The boss sends an artifact image as a JSON object and a docker image name as a string. A frontend
built when every image was a string shows "could not read a message from the boss: invalid type:
map, expected a string" and never draws the grid. This opens that page against the boss URL it is
given (the binary embeds the wasm) and requires the stages and tasks of the pipedef in
core/test/unified.rs: Build.app_image, then Package.boot and Package.in_box.

    python3 frontend/test/artifact_image.py http://127.0.0.1:7357
"""

import sys

from playwright.sync_api import sync_playwright

STAGES = [""]  # The one that holds every task goes unnamed.
TASKS = ["app_image", "boot", "in_box"]


def main():
    if len(sys.argv) != 2:
        raise SystemExit("usage: artifact_image.py http://127.0.0.1:7357")
    boss = sys.argv[1]
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(args=["--no-sandbox", "--disable-dev-shm-usage"])
        try:
            page = browser.new_page(viewport={"width": 1280, "height": 800})
            notes = []
            page.on("console", lambda msg: notes.append(f"console {msg.type}: {msg.text}"))
            page.on("pageerror", lambda err: notes.append(f"pageerror: {err}"))
            page.on(
                "requestfailed",
                lambda req: notes.append(f"failed {req.url} {req.failure}"),
            )
            page.goto(boss + "/pipeline/artifact", wait_until="domcontentloaded")
            try:
                page.wait_for_selector(
                    "body[data-started], body[data-failed]", timeout=30_000
                )
            except Exception as error:
                raise SystemExit(f"{error}\n{_failure(page, notes)}") from None
            if page.locator("body[data-failed]").count():
                raise SystemExit(_failure(page, notes))
            try:
                page.wait_for_selector(".grid .task", timeout=30_000)
            except Exception as error:
                raise SystemExit(f"{error}\n{_failure(page, notes)}") from None
            body = page.locator("body").inner_text()
            stages = [text.strip() for text in page.locator(".grid .stage").all_text_contents()]
            tasks = [text.strip() for text in page.locator(".grid .task").all_text_contents()]
            notices = [text.strip() for text in page.locator("pre.notice").all_text_contents()]
        finally:
            browser.close()
    if "could not read a message from the boss" in body:
        raise SystemExit(body)
    assert notices == [], notices
    assert stages == STAGES, stages
    assert tasks == TASKS, tasks
    print("PASS artifact image")


def _failure(page, notes):
    fetched = page.evaluate(
        "performance.getEntriesByType('resource').map(r => r.name.split('/').pop() + ' ' + r.responseStatus)"
    )
    return f"{page.locator('body').inner_text()}\nfetched: {fetched}\n" + "\n".join(notes)


if __name__ == "__main__":
    main()
