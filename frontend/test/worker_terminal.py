#!/usr/bin/env python3
"""Clicking Terminal on /workers opens a libghostty terminal over HTTP POST + SSE, runs a
command, shows its output in the terminal buffer, and closes cleanly. A stream the boss refuses
says it could not open and why, a shell that exits says so, and a stream that drops says so."""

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


def main():
    assert shell.DIST.is_dir(), f"{shell.DIST} missing; run ./frontend/build.sh first"
    server = ThreadingHTTPServer(("127.0.0.1", 0), TerminalHandler)
    port = server.server_address[1]
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    base = f"http://127.0.0.1:{port}"
    try:
        with sync_playwright() as p:
            browser = p.chromium.launch(args=["--no-sandbox", "--disable-dev-shm-usage"])
            page = browser.new_page(viewport={"width": 1280, "height": 800})
            page.goto(f"{base}/workers", wait_until="domcontentloaded")
            modal = page.locator(".terminal-window")

            def open_terminal():
                term_btn = page.locator('button[aria-label="Terminal"]').first
                term_btn.wait_for(state="visible", timeout=10000)
                term_btn.click()
                modal.wait_for(state="visible", timeout=10000)

            def close_terminal():
                page.locator(".terminal-close").click()
                modal.wait_for(state="detached", timeout=5000)

            def status_is(text):
                page.wait_for_function(
                    "(t) => document.querySelector('.terminal-status').textContent === t",
                    arg=text,
                    timeout=10000,
                )

            def screen():
                return page.evaluate(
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

            def shown(text):
                for _ in range(100):
                    if text in screen():
                        return
                    time.sleep(0.1)
                raise AssertionError(f"{text!r} not in the terminal: {screen()!r}")

            global STREAM
            open_terminal()
            # Once connected, the status says nothing more.
            status_is("")

            # Verify genuine libghostty (GhosttyWeb) + canvas rendered
            has_ghostty = page.evaluate(
                "() => Boolean(window.GhosttyWeb && document.querySelector('.terminal-host canvas') && document.querySelector('.terminal-host')._ghosttyTerm)"
            )
            assert has_ghostty, "libghostty (GhosttyWeb) terminal canvas did not mount"

            # Type command and verify output appears in libghostty's active buffer
            page.locator(".terminal-host").click()
            page.keyboard.type("echo hello-ghostty")
            page.keyboard.press("Enter")
            shown("hello-ghostty")

            # Close cleanly
            close_terminal()
            for _ in range(30):
                with SESSIONS_LOCK:
                    if not SESSIONS:
                        break
                time.sleep(0.05)
            with SESSIONS_LOCK:
                assert not SESSIONS, f"leaked terminal sessions: {list(SESSIONS.keys())}"

            # A shell that exits says so.
            open_terminal()
            status_is("")
            page.locator(".terminal-host").click()
            page.keyboard.type("exit 3")
            page.keyboard.press("Enter")
            status_is("exited")
            shown("[process exited: 3]")
            close_terminal()

            # A stream that drops once open says so.
            STREAM = "drop"
            open_terminal()
            status_is("disconnected")
            assert "process exited" not in screen(), screen()
            close_terminal()

            # Each way the boss refuses a stream: the window says it could not open, and why.
            refusals = [
                (401, "log in: this needs admin access"),
                (403, "only the boss's own pages may change anything"),
                (404, "no worker http://gpu-rig-01:7358"),
                (502, "http://gpu-rig-01:7358/terminal/stream?cols=80&rows=24: connection refused"),
            ]
            for status, why in refusals:
                STREAM = (status, why)
                open_terminal()
                status_is("could not open")
                shown(f"[{why}]")
                # A window shows nothing of the one before it.
                assert "process exited" not in screen(), screen()
                close_terminal()
            browser.close()
        print("worker_terminal.py: PASS")
    finally:
        server.shutdown()


if __name__ == "__main__":
    main()

