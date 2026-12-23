#!/usr/bin/env python3
"""The workers page's Terminal button, against a real boss whose worker is another machine.

Opens /workers on the boss URL, clicks Terminal, runs hostname and a marker, and requires the
output to be the worker's hostname, not the boss's. The cargo test terminal_vms boots two qemu
vms, the boss in one and the worker in the other. A worker whose login shell is nologin used to
print "This account is currently not available." and exit, so the hostname never arrived.

    python3 frontend/test/worker_terminal_hosts.py http://127.0.0.1:7357 worker-host boss-host
"""

import sys

from playwright.sync_api import sync_playwright

from worker_terminal import Terminal


def main():
    if len(sys.argv) != 4:
        raise SystemExit(
            "usage: worker_terminal_hosts.py http://127.0.0.1:7357 worker-host boss-host"
        )
    boss, worker_host, boss_host = sys.argv[1], sys.argv[2], sys.argv[3]
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(args=["--no-sandbox", "--disable-dev-shm-usage"])
        try:
            page = browser.new_page(viewport={"width": 1280, "height": 800})
            notes = []
            page.on("console", lambda msg: notes.append(f"console {msg.type}: {msg.text}"))
            page.on("pageerror", lambda err: notes.append(f"pageerror: {err}"))
            page.goto(boss + "/workers", wait_until="domcontentloaded")
            page.wait_for_selector("body[data-started], body[data-failed]", timeout=30_000)
            if page.locator("body[data-failed]").count():
                raise SystemExit(page.locator("body").inner_text() + "\n" + "\n".join(notes))
            terminal = Terminal(page, touch=False)
            terminal.open()
            try:
                terminal.status_is("")
            except Exception as error:
                status = page.locator(".terminal-status").inner_text()
                raise SystemExit(
                    f"the terminal did not open ({status}): {terminal.screen()!r}\n{error}"
                ) from None
            terminal.type("hostname")
            terminal.shown(worker_host)
            screen = terminal.screen()
            if "currently not available" in screen:
                raise SystemExit(f"the worker's login shell refused the terminal:\n{screen}")
            if boss_host in screen:
                raise SystemExit(
                    f"the terminal ran on the boss ({boss_host}), not the worker "
                    f"({worker_host}):\n{screen}"
                )
            terminal.type("echo marker-$((6 * 7))")
            terminal.shown("marker-42")
            terminal.close()
        finally:
            browser.close()
    print("PASS worker terminal hosts")


if __name__ == "__main__":
    main()
