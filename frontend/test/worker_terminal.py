#!/usr/bin/env python3
"""Clicking Terminal on /workers opens a libghostty terminal over HTTP POST + SSE, runs a
command, shows its output in the terminal buffer, and closes cleanly. A stream the boss refuses
says it could not open and why, a shell that exits says so, and a stream that drops says so. All
of that in Chromium and WebKit; and in WebKit on a phone, 390 and 320px wide with touch, the
window fits the screen without sideways scroll, takes typed text, closes with its button, and its
buttons take a finger.

The boss is shell.py's stand-in. Like shell.py, it runs in Playwright's image (see shell_nav.rs)."""

import base64
import fcntl
import json
import os
import pty
import select
import signal
import struct
import subprocess
import sys
import termios
import threading
import time
import uuid
from http.server import ThreadingHTTPServer
from urllib.parse import parse_qs, urlparse

from playwright.sync_api import sync_playwright

import disabled_task
import shell

shell.ME = b'{"name":"admin","role":"admin","logged_in":true}'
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

SESSIONS = {}
SESSIONS_LOCK = threading.Lock()
# How the next stream is answered: None for a shell, (status, body) to refuse it, or "drop" to hang
# up once it is ready.
STREAM = None


class TerminalHandler(shell.Handler):
    def do_GET(self):
        parsed = urlparse(self.path)
        if parsed.path == "/api/worker-terminal/stream":
            self._handle_terminal_stream(parse_qs(parsed.query))
            return
        super().do_GET()

    def do_POST(self):
        parsed = urlparse(self.path)
        qs = parse_qs(parsed.query)
        length = int(self.headers.get("Content-Length", "0"))
        body = self.rfile.read(length) if length else b""
        if parsed.path == "/api/worker-terminal/input":
            sid = (qs.get("id") or [""])[0]
            with SESSIONS_LOCK:
                sess = SESSIONS.get(sid)
            if not sess:
                self.send_response(404)
                self.end_headers()
                return
            os.write(sess["master"], body)
            self.send_response(204)
            self.end_headers()
            return
        if parsed.path == "/api/worker-terminal/resize":
            sid = (qs.get("id") or [""])[0]
            with SESSIONS_LOCK:
                sess = SESSIONS.get(sid)
            if not sess:
                self.send_response(404)
                self.end_headers()
                return
            sz = json.loads(body.decode("utf-8") or "{}")
            cols = int(sz.get("cols", 80))
            rows = int(sz.get("rows", 24))
            fcntl.ioctl(
                sess["master"],
                termios.TIOCSWINSZ,
                struct.pack("HHHH", rows, cols, 0, 0),
            )
            self.send_response(204)
            self.end_headers()
            return
        if parsed.path == "/api/worker-terminal/close":
            sid = (qs.get("id") or [""])[0]
            self._close_session(sid)
            self.send_response(204)
            self.end_headers()
            return
        self.send_response(404)
        self.end_headers()

    def _close_session(self, sid):
        with SESSIONS_LOCK:
            sess = SESSIONS.pop(sid, None)
        if not sess:
            return
        try:
            os.killpg(sess["proc"].pid, signal.SIGHUP)
        except OSError:
            pass
        try:
            os.close(sess["master"])
        except OSError:
            pass
        try:
            sess["proc"].wait(timeout=1)
        except Exception:
            try:
                sess["proc"].kill()
            except OSError:
                pass

    def _handle_terminal_stream(self, qs):
        if isinstance(STREAM, tuple):
            status, body = STREAM
            self.send_response(status)
            self.send_header("Content-Type", "text/plain; charset=utf-8")
            self.send_header("Content-Length", str(len(body.encode())))
            self.end_headers()
            self.wfile.write(body.encode())
            return
        cols = int((qs.get("cols") or ["80"])[0])
        rows = int((qs.get("rows") or ["24"])[0])
        master, slave = pty.openpty()
        fcntl.ioctl(master, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
        env = dict(os.environ, TERM="xterm-256color")
        proc = subprocess.Popen(
            ["/bin/sh", "-i"],
            stdin=slave,
            stdout=slave,
            stderr=slave,
            start_new_session=True,
            env=env,
        )
        os.close(slave)
        sid = str(uuid.uuid4())
        with SESSIONS_LOCK:
            SESSIONS[sid] = {"master": master, "proc": proc, "closed": False}

        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Cache-Control", "no-cache")
        self.end_headers()
        try:
            ready = f"event: ready\ndata: {sid}\n\n".encode("utf-8")
            self.wfile.write(ready)
            self.wfile.flush()
            if STREAM == "drop":
                self.close_connection = True
                return
            while True:
                r, _, _ = select.select([master], [], [], 0.2)
                if r:
                    try:
                        chunk = os.read(master, 4096)
                    except OSError:
                        break
                    if not chunk:
                        break
                    b64 = base64.b64encode(chunk).decode("ascii")
                    self.wfile.write(f"event: data\ndata: {b64}\n\n".encode("utf-8"))
                    self.wfile.flush()
                elif proc.poll() is not None:
                    break
            code = proc.wait(timeout=1) if proc.poll() is None else proc.returncode
            self.wfile.write(f"event: exit\ndata: {code}\n\n".encode("utf-8"))
            self.wfile.flush()
        except (BrokenPipeError, ConnectionResetError, OSError):
            pass
        finally:
            self._close_session(sid)


SIDEWAYS = disabled_task.SIDEWAYS


class Terminal:
    """The workers page's terminal window in one page, opened and closed by tapping on touch."""

    def __init__(self, page, touch):
        self.page = page
        self.touch = touch
        self.modal = page.locator(".terminal-window")

    def press(self, locator):
        if self.touch:
            locator.tap()
        else:
            locator.click()

    def open(self):
        button = self.page.locator('button[aria-label="Terminal"]').first
        button.wait_for(state="visible", timeout=10000)
        self.press(button)
        self.modal.wait_for(state="visible", timeout=10000)

    def close(self):
        self.press(self.page.locator(".terminal-close"))
        self.modal.wait_for(state="detached", timeout=5000)
        for _ in range(30):
            with SESSIONS_LOCK:
                if not SESSIONS:
                    break
            time.sleep(0.05)
        with SESSIONS_LOCK:
            assert not SESSIONS, f"leaked terminal sessions: {list(SESSIONS.keys())}"

    def status_is(self, text):
        self.page.wait_for_function(
            "(t) => document.querySelector('.terminal-status').textContent === t",
            arg=text,
            timeout=10000,
        )

    def screen(self):
        return self.page.evaluate(
            """() => {
                const term = document.querySelector('.terminal-host')?._ghosttyTerm;
                if (!term) return '';
                const buf = term.buffer.active;
                let text = '';
                for (let i = 0; i < buf.length; i++) {
                    const line = buf.getLine(i);
                    if (line) text += line.translateToString(true) + '\\n';
                }
                return text;
            }"""
        )

    def shown(self, text):
        for _ in range(100):
            if text in self.screen():
                return
            time.sleep(0.1)
        raise AssertionError(f"{text!r} not in the terminal: {self.screen()!r}")

    def type(self, line):
        self.press(self.page.locator(".terminal-host"))
        self.page.keyboard.type(line)
        self.page.keyboard.press("Enter")


def a_terminal_runs_and_says_how_it_ended(browser, base):
    global STREAM
    STREAM = None
    page = browser.new_page(viewport={"width": 1280, "height": 800})
    page.goto(f"{base}/workers", wait_until="domcontentloaded")
    t = Terminal(page, touch=False)
    t.open()
    # Once connected, the status says nothing more.
    t.status_is("")
    has_ghostty = page.evaluate(
        "() => Boolean(window.GhosttyWeb && document.querySelector('.terminal-host canvas') && document.querySelector('.terminal-host')._ghosttyTerm)"
    )
    assert has_ghostty, "libghostty (GhosttyWeb) terminal canvas did not mount"
    # The shell's answer, not the echo of what was typed.
    t.type("echo hello-$((6 * 7))")
    t.shown("hello-42")
    t.close()

    # A shell that exits says so.
    t.open()
    t.status_is("")
    t.type("exit 3")
    t.status_is("exited")
    t.shown("[process exited: 3]")
    t.close()

    # A stream that drops once open says so.
    STREAM = "drop"
    t.open()
    t.status_is("disconnected")
    assert "process exited" not in t.screen(), t.screen()
    t.close()

    # Each way the boss refuses a stream: the window says it could not open, and why.
    refusals = [
        (401, "log in: this needs admin access"),
        (403, "only the boss's own pages may change anything"),
        (404, "no worker http://gpu-rig-01:7358"),
        (502, "http://gpu-rig-01:7358/terminal/stream?cols=80&rows=24: connection refused"),
    ]
    for status, why in refusals:
        STREAM = (status, why)
        t.open()
        t.status_is("could not open")
        t.shown(f"[{why}]")
        # A window shows nothing of the one before it.
        assert "process exited" not in t.screen(), t.screen()
        t.close()
    STREAM = None
    page.close()


def a_phone_s_terminal_fits_and_takes_a_finger(browser, base):
    failures = []
    for width in (390, 320):
        context = browser.new_context(
            viewport={"width": width, "height": 800}, is_mobile=True, has_touch=True
        )
        page = context.new_page()
        page.goto(f"{base}/workers", wait_until="domcontentloaded")
        where = f"{width}px"
        t = Terminal(page, touch=True)
        t.open()
        t.status_is("")
        window = t.modal.bounding_box()
        if window["x"] < 0 or window["x"] + window["width"] > width:
            failures.append(f"{where}: the terminal window is {window}, wider than the screen")
        failures += [f"{where}: {m}" for m in page.evaluate(SIDEWAYS)]
        for name, selector in [("Terminal", 'button[aria-label="Terminal"]'), ("Close", ".terminal-close")]:
            box = page.locator(selector).first.bounding_box()
            if box["width"] < disabled_task.FINGER or box["height"] < disabled_task.FINGER:
                failures.append(f"{where}: {name} is {box}, under {disabled_task.FINGER}px")
        t.type(f"echo phone-$(({width} + 1))")
        t.shown(f"phone-{width + 1}")
        t.close()
        context.close()
    assert not failures, "\n".join(failures)


def main():
    shell.require_fresh_dist()
    server = ThreadingHTTPServer(("127.0.0.1", 0), TerminalHandler)
    port = server.server_address[1]
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    base = f"http://127.0.0.1:{port}"
    failed = 0
    try:
        with sync_playwright() as playwright:
            chromium = playwright.chromium.launch(args=["--no-sandbox", "--disable-dev-shm-usage"])
            webkit = playwright.webkit.launch()
            tests = [
                (a_terminal_runs_and_says_how_it_ended, "chromium", chromium),
                (a_terminal_runs_and_says_how_it_ended, "webkit", webkit),
                (a_phone_s_terminal_fits_and_takes_a_finger, "webkit", webkit),
            ]
            for test, name, browser in tests:
                try:
                    test(browser, base)
                    print(f"PASS {test.__name__} ({name})")
                except Exception as error:
                    failed += 1
                    print(f"FAIL {test.__name__} ({name})\n{error}")
            webkit.close()
            chromium.close()
    finally:
        server.shutdown()
    if failed:
        sys.exit(1)


if __name__ == "__main__":
    main()

