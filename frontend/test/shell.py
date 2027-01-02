#!/usr/bin/env python3
"""The shell stays put, and the first document stays inside one burst.

Nathaniel's rule of thumb (endtimes.dev, "Why your website should be under 14kB"): a new
connection sends about 10 TCP packets first, 10 x 1460 = 14600 bytes on the wire, then waits.
That budget is the HTML document, headers included: the chrome. The first visit also downloads
the wasm and, on top of that, Syeve (the AI; issues #6 and #7). Those are larger than the burst
and the document check does not fail for them. What it does demand:

- the document's own transferSize, headers included, fits in the burst
- a first visit that also downloads Syeve still passes that document check
- in-app navigation does not re-download the shell (wasm, JS, CSS, fonts) or any other large body
- back and forward restore the URL and the visible page without a shell reload
- a repeat load takes large assets from cache instead of transferring them again
- a large text/wasm/css/js response is actually compressed
- the same large asset is not fetched twice
- WebKit, as an iPhone, starts the app over TLS as the boss speaks it, on a first visit and on a
  second whose connections resume the TLS session
- before the wasm loads, the document has already painted that route's frame: the real header,
  nav and account control, not a blank page and not the wordmark alone. Releasing the wasm mounts
  the app in that same header. The document's transfer, headers included, stays inside the burst
- with every response a long round trip away, a cold load shows the grid after three of them
  (document, shell, snapshot): the app waits on nothing else before it opens the page's stream

The server is local and speaks the same cache and gzip rules as the boss's embedded files.
It never talks to a live bettertest. Syeve is not in the product yet, so this file serves a
stand-in payload and the size test requests it after the frame is up.
"""

import gzip
import json
import os
import re
import ssl
import subprocess
import sys
import tempfile
import threading
import time
import traceback
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlparse

ROOT = Path(__file__).resolve().parents[1]
DIST = ROOT / "dist"
# 10 packets x 1460 bytes of payload, the first burst the article is about.
FIRST_BURST = 10 * 1460
# A body above this that is text, script, style or wasm and is not actually smaller on the wire
# is the waste the test is here to catch.
SHOULD_COMPRESS = 2048
TASK = "11111111-1111-1111-1111-111111111111"
OTHER = "22222222-2222-2222-2222-222222222222"
RUN = "6dfde700-0000-0000-0000-000000000001"
SHELL_SUFFIXES = (".wasm", ".js", ".css", ".woff2")
# Stand-in for Syeve. Incompressible, and larger than the burst, so the size test has really
# seen a first visit that also downloaded the AI. The product does not serve this yet.
SYEVE_PATH = "/syeve/model.bin"
SYEVE_BODY = os.urandom(20_000)

# Filled by the size test and printed at the end, so the run leaves real numbers behind.
MEASUREMENTS = {}
# Over TLS, whether each request came on a resumed session.
RESUMED = []
# What browsers that could not start the app reported to /api/startup-error.
STARTUP_ERRORS = []
# While set, the wasm is served corrupt, so the app cannot start.
BREAK_WASM = threading.Event()


def accepts_gzip(header):
    """Same rule as accepts_gzip in core/src/boss/mod.rs."""
    for part in header.split(","):
        params = [p.strip() for p in part.split(";")]
        if not params or params[0].lower() != "gzip":
            continue
        refused = False
        for param in params[1:]:
            name, _, value = param.partition("=")
            if name.strip().lower() != "q":
                continue
            try:
                if float(value.strip()) <= 0:
                    refused = True
            except ValueError:
                pass
        if not refused:
            return True
    return False


def compressible(path):
    """Same set as compressible() in core/src/boss/mod.rs. SVG is excluded: Chrome refetches a
    gzipped SVG image on the next load."""
    ext = path.rsplit(".", 1)[-1]
    return ext in {"html", "css", "js", "wasm", "json", "txt", "map"}


def cache_control(path):
    if path == "index.html":
        return "no-cache"
    return "public, max-age=31536000, immutable"


def content_type(path):
    return {
        ".html": "text/html",
        ".css": "text/css",
        ".js": "text/javascript",
        ".wasm": "application/wasm",
        ".svg": "image/svg+xml",
        ".png": "image/png",
        ".woff2": "font/woff2",
        ".txt": "text/plain",
        ".json": "application/json",
    }.get(Path(path).suffix, "application/octet-stream")


def task_run(task_id, name):
    return {
        "id": task_id,
        "name": name,
        "state": "pass",
        "started": 1_000,
        "ended": 2_500,
        "carried_from": None,
    }


def pipedef_task(name):
    """A task as a pipedef declares it."""
    return {
        "name": name,
        "labels": ["x86"],
        "image": None,
        "vm": None,
        "arch": None,
        "timeout": None,
        "sandbox": None,
        "needs": [],
        "secrets": [],
    }


def pipeline_of(name, tasks, runs, pipelines=None):
    """A pipeline as a snapshot has it: its pipedef's tasks, by name, and its runs."""
    return {
        "name": name,
        "pipelines": pipelines or [name],
        "pipeline": {"Ok": {"tasks": [pipedef_task(task) for task in tasks], "sandboxes": {}}},
        "runs": runs,
    }


def pipeline_body(name, task_name, task_id):
    run = {
        "id": RUN,
        "pipeline": name,
        "state": "pass",
        "commit": None,
        "tasks": [task_run(task_id, task_name)],
    }
    return pipeline_of(name, [task_name], [run], ["app", "docs"])


def task_body(task_id, name, pipeline):
    run = {
        "id": RUN,
        "pipeline": pipeline,
        "state": "pass",
        "commit": None,
        "tasks": [task_run(task_id, name)],
    }
    return {
        "now": 10_000,
        "run": run,
        "carried_from": None,
        "log_deleted": None,
        "artifacts_deleted": None,
        "task": task_id,
        "lines": [{"stream": "stdout", "line": "shell-nav-marker"}],
        "artifacts": [],
        "playwright_trace": None,
    }


def snapshot(body):
    return json.dumps({"Snapshot": body}).encode()


def part(kind, body):
    """A snapshot message of the tab's stream: the workers, or a pipeline, its runs as the boss
    sends them."""
    if kind == "Pipeline":
        body = {**body, "runs": [wire(run) for run in body["runs"]]}
    return json.dumps({"Snapshot": {kind: body}}).encode()


def wire(run):
    """A run in a snapshot's short form (shared's compact): each task a list, its id the difference
    from the one before it and each time the difference from the time before."""
    last = at = 0

    def time(t):
        nonlocal at
        if t is None:
            return None
        t, at = t - at, t
        return t

    tasks = []
    workers = []
    for t in run["tasks"]:
        n = uuid.UUID(t["id"]).int
        step, last = (n - last) % (1 << 128), n
        started, ended = time(t.get("started")), time(t.get("ended"))
        worker = t.get("worker")
        if worker is not None and worker not in workers:
            workers.append(worker)
        row = [step, t["name"], t["state"], started, ended, t.get("carried_from"), None if worker is None else workers.index(worker)]
        # A disabled task ends with true; an enabled one leaves that out (shared's compact).
        if t.get("disabled"):
            row.append(True)
        tasks.append(row)
    return [run["id"], run["pipeline"], run["state"], run["commit"], tasks, workers]


def log_table(x, name, lines):
    return {
        "type": "table",
        "domain": {"x": x},
        "header": {"values": [name]},
        "cells": {"values": [[f"{name} line {i}" for i in range(lines)]], "height": 22},
    }


# What /api/run/<id>/views says for RUN: one of each kind of view the demo pipedef has.
VIEWS = json.dumps(
    [
        {
            "name": "tasks_by_state",
            "wide": False,
            "figure": {
                "data": [{"type": "pie", "labels": ["unit", "smoke", "e2e"], "values": [12, 1, 3]}]
            },
        },
        {
            "name": "seconds_per_task",
            "wide": False,
            "figure": {"data": [{"type": "bar", "x": ["unit", "e2e"], "y": [0.6, 4.0]}]},
        },
        {
            "name": "tasks_passed",
            "wide": False,
            "figure": {
                "data": [
                    {"type": "indicator", "mode": "number", "value": 16, "number": {"suffix": " / 16"}}
                ]
            },
        },
        {
            "name": "logs",
            "wide": True,
            "figure": {
                "data": [log_table([0, 0.49], "unit", 60), log_table([0.51, 1], "e2e", 60)],
                "layout": {"height": 300},
            },
        },
        {"name": "report", "wide": True, "page": f"/api/run/{RUN}/artifact/e2e/report.html"},
    ]
).encode()
# A report draws itself with a script, which the sandbox lets run in an origin of its own.
REPORT = b"""<!DOCTYPE html><html><body><script>
document.body.innerHTML = '<h1 id="drawn">report drawn by its script in origin ' + origin + '</h1>';
</script></body></html>"""

PIPELINES = {
    "app": part("Pipeline", pipeline_body("app", "unit", TASK)),
    "docs": part("Pipeline", pipeline_body("docs", "spell", OTHER)),
}

# Cleared while a test holds back every pipeline but the page's own, which the page loads the other
# tabs from, so a switch can be watched with the previous grid still up. Every other stream
# answers at once.
RELEASED = threading.Event()
RELEASED.set()
# Paths whose next stream opens and then says nothing, not even a ping, as a dead connection does.
SILENT = set()
# Streams, by path, whose next connection sends its snapshot and then nothing, not even pings.
HUSHED = set()
# For a task: the events its stream sends after the snapshot, each a message's body.
TASK_EVENTS = {}
# What the stream of a run older than its pipeline's snapshot holds, by path: the run and the one
# before it, then its events. Any other run's is a 404, as for a run the pipeline does not have.
OLDER = {}
# A page of a task's history, by its stream's path and query, and its events. Any other is a 404.
HISTORIES = {}
TASKS = {
    TASK: snapshot(task_body(TASK, "unit", "app")),
    OTHER: snapshot(task_body(OTHER, "spell", "docs")),
}
WORKERS = part("Workers", {"now": 10_000, "workers": []})
# The first pipeline, which `/` shows, as the document names it. None: the boss has none.
FIRST = "app"
# The web ui's build, as the document and every stream name it.
BUILD = "0123456789abcdef"
# Who the document says the browser is, and what /api/users lists. Other tests change
# them.
ME = b'{"name":"logged out","role":"admin","logged_in":false}'
# As the boss lists them: logged out is always there.
LOGGED_OUT = {
    "id": 0,
    "name": "logged out",
    "role": "admin",
    "passwords": 0,
    "tokens": 0,
    "certs": [],
    "keys": [],
}
USERS = json.dumps([LOGGED_OUT]).encode()
# POSTs the boss refuses, by path, with why: a test sets them, the rest go through.
REFUSED = {}


def listed(parts):
    """Every pipeline any of `parts` lists, in order, then every one they are of."""
    bodies = [json.loads(part)["Snapshot"]["Pipeline"] for part in parts]
    names = [name for body in bodies for name in body["pipelines"] + [body["name"]]]
    return list(dict.fromkeys(names))


def listing_the_same(parts):
    """`parts`, each listing the same pipelines (`listed`), as a boss's snapshots do: the page goes
    by the newest list."""
    names = listed(parts)
    bodies = [json.loads(part)["Snapshot"]["Pipeline"] for part in parts]
    return [json.dumps({"Snapshot": {"Pipeline": {**body, "pipelines": names}}}).encode()
            for body in bodies]


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, fmt, *args):
        sys.stderr.write("shell-server " + (fmt % args) + "\n")

    def do_POST(self):
        length = int(self.headers.get("Content-Length", "0"))
        body = self.rfile.read(length)
        path = urlparse(self.path).path
        if path == "/api/startup-error":
            STARTUP_ERRORS.append(body.decode("utf-8", "replace"))
        if path in REFUSED:
            refusal = REFUSED[path].encode()
            self.send_response(409)
            self.send_header("Content-Type", "text/plain")
            self.send_header("Content-Length", str(len(refusal)))
            self.end_headers()
            self.wfile.write(refusal)
            return
        # A token the boss makes is handed over in the reply; anything else says nothing.
        reply = b'{"token":"t0ken"}' if path == "/api/new-token" else b"{}"
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(reply)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(reply)

    def do_HEAD(self):
        """A task's or a run's stream, as the boss answers HEAD: its status alone, 404 for one it has
        not."""
        path = urlparse(self.path).path
        known = path in OLDER or self.path in HISTORIES or path.split("/")[3] in TASKS
        self.send_response(200 if known else 404)
        self.send_header("Content-Length", "0")
        self.end_headers()

    def do_GET(self):
        if isinstance(self.connection, ssl.SSLSocket):
            RESUMED.append(self.connection.session_reused)
        path = urlparse(self.path).path
        if path == "/api/pipelines":
            self._json(b'["app","docs"]')
            return
        if path == "/api/secrets":
            me = json.loads(ME)
            if me["role"] != "admin":
                self.send_error(401)
                return
            self._json(b'["API_KEY"]')
            return
        if path == "/api/users":
            if USERS is None or json.loads(ME)["role"] != "admin":
                # What the boss answers someone below admin.
                refusal = b"log in to do this: it needs admin access"
                self.send_response(401)
                self.send_header("Content-Type", "text/plain")
                self.send_header("Content-Length", str(len(refusal)))
                self.end_headers()
                self.wfile.write(refusal)
                return
            self._json(USERS)
            return
        if path == "/api/events":
            # The workers, the page's own pipeline, then every other, each a message, as the boss
            # sends them.
            first = parse_qs(urlparse(self.path).query, keep_blank_values=True).get("first", [""])
            pipelines = list(PIPELINES.values())
            pipelines.sort(key=lambda body: body != PIPELINES.get(first[0]))
            pipelines = listing_the_same(pipelines)
            self._sse(WORKERS, *pipelines[:1], later=pipelines[1:])
            return
        if path.startswith("/api/task/") and path.endswith("/events"):
            task = path.split("/")[3]
            body = TASKS.get(task)
            if body is None:
                self.send_error(404)
                return
            # A running task's events come one at a time, each in a render of its own.
            self._sse(body, later=TASK_EVENTS.get(task, ()), gap=0.3)
            return
        if self.path in HISTORIES:
            history, events = HISTORIES[self.path]
            self._sse(snapshot(history), later=events, gap=0.5)
            return
        if path.startswith("/api/pipeline/") and path.endswith("/events"):
            if path not in OLDER:
                self.send_error(404)
                return
            runs, events = OLDER[path]
            self._sse(snapshot(runs), later=events, gap=1.5)
            return
        if path == f"/api/run/{RUN}/views":
            self._json(VIEWS)
            return
        if path.startswith("/api/run/") and path.endswith("/views"):
            # Other runs' pipedefs have no views. A 404 would put a notice on the page whenever
            # it arrived, moving everything below it.
            self._json(b"[]")
            return
        if path == f"/api/run/{RUN}/artifact/e2e/report.html":
            # As the boss serves an HTML artifact.
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Security-Policy", "sandbox allow-scripts")
            self.send_header("Content-Length", str(len(REPORT)))
            self.end_headers()
            self.wfile.write(REPORT)
            return
        if path == SYEVE_PATH:
            # Background AI payload. Immutable like any other big file, and not the document.
            self._raw(SYEVE_BODY, "application/octet-stream", "public, max-age=31536000, immutable")
            return
        if self._app_page(path):
            # What the app starts from, as the boss writes it into every page.
            me = json.loads(ME)
            first = FIRST if me["role"] != "none" else None
            settings = {"artifact_days": None, "log_days": None} if me["role"] != "none" else None
            boot = {"build": BUILD, "me": me, "first": first, "https": None, "settings": settings}
            boot["artifact_port"] = 7359
            boot = json.dumps(boot).encode()
            script = b'<script id="boot" type="application/json">' + boot + b"</script><header"
            self._file("index.html", lambda html: html.replace(b"<header", script, 1))
            return
        rel = path.lstrip("/")
        if not rel or ".." in rel.split("/"):
            self.send_error(404)
            return
        file = (DIST / rel).resolve()
        if not str(file).startswith(str(DIST.resolve())) or not file.is_file():
            self.send_error(404)
            return
        self._file(rel)

    def _app_page(self, path):
        if path in {"/", "/workers", "/settings", "/users", "/secrets", "/login"}:
            return True
        return path.startswith("/pipeline/") or path.startswith("/task/")

    def _raw(self, body, mime, cache):
        self.send_response(200)
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", cache)
        self.end_headers()
        self.wfile.write(body)

    def _json(self, body):
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(body)

    def _sse(self, *now, later=(), gap=0):
        # A snapshot, then silence the client can hold. A closed stream would reconnect.
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Cache-Control", "no-cache")
        self.end_headers()
        path = urlparse(self.path).path
        if path in SILENT:
            SILENT.discard(path)
            self.wfile.flush()
            threading.Event().wait(120)
            return
        try:
            for body in now:
                self.wfile.write(f"id: {BUILD}\nevent: message\ndata: ".encode() + body + b"\n\n")
            self.wfile.flush()
            # The rest have not arrived yet: the page must keep showing what it had, which a test
            # can only see if this wait is long enough to paint.
            if later:
                RELEASED.wait()
            for body in later:
                threading.Event().wait(gap)
                self.wfile.write(b"event: message\ndata: " + body + b"\n\n")
                self.wfile.flush()
            if path in HUSHED:
                HUSHED.discard(path)
                threading.Event().wait(120)
                return
            while True:
                threading.Event().wait(15)
                self.wfile.write(b"event: ping\ndata: \n\n")
                self.wfile.flush()
        except (BrokenPipeError, ConnectionResetError):
            return

    def _file(self, rel, change=lambda data: data):
        data = change((DIST / rel).read_bytes())
        if rel.endswith(".wasm") and BREAK_WASM.is_set():
            data = b"not wasm" + data
        accept = self.headers.get("Accept-Encoding", "")
        encoding = None
        if compressible(rel) and accepts_gzip(accept):
            compressed = gzip.compress(data, compresslevel=9)
            if len(compressed) < len(data):
                data = compressed
                encoding = "gzip"
        self.send_response(200)
        self.send_header("Content-Type", content_type(rel))
        self.send_header("Cache-Control", cache_control(rel))
        self.send_header("Content-Length", str(len(data)))
        if compressible(rel):
            self.send_header("Vary", "accept-encoding")
        if encoding:
            self.send_header("Content-Encoding", encoding)
        self.end_headers()
        self.wfile.write(data)


# What trunk compiles into frontend/dist. The same set as core/dist_fresh.rs: the frontend,
# shared (the wasm deserializes the boss with it), and the workspace Cargo.toml and Cargo.lock
# (the release profile and the crate versions). Tests are left out: trunk builds with cfg(test) off.
DIST_STALE = (
    "frontend/dist is missing or older than the frontend or shared "
    "(or Cargo.toml / Cargo.lock): run ./build.sh (or frontend/build.sh) first"
)


def dist_inputs():
    repo = ROOT.parent
    files = [
        repo / "Cargo.toml",
        repo / "Cargo.lock",
        ROOT / "Cargo.toml",
        ROOT / "Trunk.toml",
        ROOT / "index.html",
        ROOT / "style.css",
        repo / "shared" / "Cargo.toml",
    ]
    for folder in (ROOT / "src", ROOT / "assets", repo / "shared" / "src"):
        files.extend(path for path in folder.rglob("*") if path.is_file())
    return files


def dist_stale():
    index = DIST / "index.html"
    if not index.exists():
        return True
    built = index.stat().st_mtime
    return any(path.stat().st_mtime > built for path in dist_inputs() if path.exists())


def require_fresh_dist():
    if dist_stale():
        raise SystemExit(DIST_STALE)


def start_server(tls=False):
    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    if tls:
        server.socket = tls_context().wrap_socket(
            server.socket, server_side=True, do_handshake_on_connect=False
        )
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    host, port = server.server_address
    return server, f"{'https' if tls else 'http'}://{host}:{port}"


def tls_context():
    """TLS as the boss speaks it: HTTP/1.1, a client certificate asked for without insisting,
    and sessions that resume (Python sets the session id context OpenSSL needs for that)."""
    folder = Path(tempfile.mkdtemp())
    cert, key = folder / "boss.crt", folder / "boss.key"
    subprocess.check_call(
        ["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256"]
        + ["-nodes", "-days", "1", "-subj", "/CN=localhost", "-keyout", key, "-out", cert],
        stderr=subprocess.DEVNULL,
    )
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(cert, key)
    context.load_verify_locations(cert)
    context.verify_mode = ssl.CERT_OPTIONAL
    return context


def shell_path(url):
    path = urlparse(url).path
    # Syeve is the background AI, not the chrome. A navigation that transfers it is still a
    # large uncached body and fails that check separately.
    if "syeve" in path.lower():
        return False
    return path.endswith(SHELL_SUFFIXES) or path.startswith("/assets/")


def code_path(url):
    path = urlparse(url).path
    return path.endswith((".wasm", ".js", ".css", ".html"))


class Page:
    def __init__(self, browser, base):
        self.base = base
        self.context = browser.new_context()
        self.page = self.context.new_page()
        self.page.set_default_timeout(30_000)
        self.responses = []
        self.page.on("response", lambda response: self.responses.append(response))

    def close(self):
        self.context.close()

    def goto_app(self):
        self.page.goto(self.base + "/pipeline/app", wait_until="domcontentloaded")
        self.page.wait_for_selector(f"a[href='/task/{TASK}']")
        self.page.evaluate("() => { window.__btShell = 1 }")

    def shell_alive(self):
        return self.page.evaluate("() => window.__btShell") == 1

    def resources_since_clear(self):
        # startTime, not only clearResourceTimings: a fetch that began on the previous page can
        # land in the buffer after the clear, and that is not this navigation.
        self.page.evaluate(
            """() => {
                window.__btSince = performance.now();
                performance.clearResourceTimings();
            }"""
        )

    def resources(self):
        return self.page.evaluate(
            """() => performance.getEntriesByType('resource').filter(e =>
                window.__btSince === undefined || e.startTime >= window.__btSince
            ).map(e => ({
                name: e.name,
                transferSize: e.transferSize,
                encodedBodySize: e.encodedBodySize,
                decodedBodySize: e.decodedBodySize,
                initiatorType: e.initiatorType,
                startTime: e.startTime
            }))"""
        )

    def navigation(self):
        return self.page.evaluate(
            """() => {
                const e = performance.getEntriesByType('navigation')[0];
                if (!e) return null;
                return {
                    transferSize: e.transferSize,
                    encodedBodySize: e.encodedBodySize,
                    decodedBodySize: e.decodedBodySize
                };
            }"""
        )

    def assert_no_shell_transfer(self, where):
        assert self.shell_alive(), f"{where}: the document reloaded (shell marker is gone)"
        moved = []
        wire = []
        for entry in self.resources():
            if entry["transferSize"] <= 0:
                continue
            path = urlparse(entry["name"]).path
            wire.append(
                {
                    "path": path,
                    "transferSize": entry["transferSize"],
                    "decodedBodySize": entry["decodedBodySize"],
                }
            )
            if shell_path(entry["name"]):
                moved.append(entry)
        MEASUREMENTS[where] = wire
        assert not moved, f"{where}: shell transferred again: {json.dumps(moved)}"
        bulky = [entry for entry in wire if entry["transferSize"] > SHOULD_COMPRESS]
        assert not bulky, (
            f"{where}: a large body transferred during navigation "
            f"(shell or Syeve): {json.dumps(bulky)}"
        )


def test_in_app_navigation_does_not_redownload_the_shell(browser, base):
    page = Page(browser, base)
    try:
        page.goto_app()
        # The other pipeline is a tab on this page. Same component, new identity: the shell stays.
        page.resources_since_clear()
        page.page.locator("a[href='/pipeline/docs']").click()
        page.page.wait_for_selector("text=spell")
        assert page.page.url.endswith("/pipeline/docs")
        page.assert_no_shell_transfer("other pipeline")

        page.resources_since_clear()
        page.page.locator("a[href='/pipeline/app']").click()
        page.page.wait_for_selector(f"a[href='/task/{TASK}']")
        page.assert_no_shell_transfer("back to app")

        page.resources_since_clear()
        page.page.locator(f"a[href='/task/{TASK}']").click()
        page.page.wait_for_selector("text=shell-nav-marker")
        assert f"/task/{TASK}" in page.page.url
        page.assert_no_shell_transfer("open task")

        page.resources_since_clear()
        page.page.locator("header a[href='/workers']:visible").click()
        page.page.wait_for_selector("text=No workers yet")
        assert page.page.url.endswith("/workers")
        page.assert_no_shell_transfer("workers")
    finally:
        page.close()


def test_back_and_forward_restore_the_page_without_a_shell_reload(browser, base):
    page = Page(browser, base)
    try:
        page.goto_app()
        page.page.locator(f"a[href='/task/{TASK}']").click()
        page.page.wait_for_selector("text=shell-nav-marker")

        page.resources_since_clear()
        page.page.evaluate("() => history.back()")
        page.page.wait_for_url("**/pipeline/app")
        page.page.wait_for_selector(f"a[href='/task/{TASK}']")
        assert page.page.locator("text=shell-nav-marker").count() == 0
        assert "6dfde7" in page.page.locator(".grid .run a").inner_text()
        assert "unit" in page.page.locator(".grid .task").inner_text()
        page.assert_no_shell_transfer("back")

        page.resources_since_clear()
        page.page.evaluate("() => history.forward()")
        page.page.wait_for_url(f"**/task/{TASK}")
        page.page.wait_for_selector("text=shell-nav-marker")
        assert "unit" in page.page.locator("header:visible").inner_text()
        page.assert_no_shell_transfer("forward")
    finally:
        page.close()


def test_repeat_visit_uses_the_cache_for_the_shell(browser, base):
    page = Page(browser, base)
    try:
        page.goto_app()
        # Let the fonts finish so the reload is a cache check, not a race with the first fetch.
        page.page.wait_for_function('() => document.fonts.status === "loaded"')
        page.page.reload(wait_until="domcontentloaded")
        page.page.wait_for_selector(f"a[href='/task/{TASK}']")
        nav = page.navigation()
        assert nav is not None
        MEASUREMENTS["repeat_document"] = nav
        assert 0 < nav["transferSize"] < FIRST_BURST, (
            f"repeat document wire size {nav['transferSize']} is outside a small recheck"
        )
        seen = []
        for entry in page.resources():
            path = urlparse(entry["name"]).path
            # wasm, JS, CSS, and the fonts are the shell that must come from cache.
            # Chrome sometimes refetches a small SVG image on reload anyway; that is a few
            # hundred bytes, and the large-asset check below still fails a real miss.
            if not path.endswith(SHELL_SUFFIXES):
                continue
            seen.append(entry)
            assert entry["transferSize"] == 0, (
                f"repeat visit transferred {entry['name']} "
                f"({entry['transferSize']} bytes on the wire, "
                f"decoded {entry['decodedBodySize']})"
            )
        names = [urlparse(entry["name"]).path for entry in seen]
        assert any(name.endswith(".wasm") for name in names), (
            f"reload did not record the wasm at all, so the cache claim is unmeasured: {names}"
        )
        again = [
            entry
            for entry in page.resources()
            if entry["transferSize"] > SHOULD_COMPRESS
        ]
        assert not again, (
            f"repeat visit transferred a large asset with no cache: {json.dumps(again)}"
        )
    finally:
        page.close()


def test_transfer_sizes_stay_within_the_first_burst_rule(browser, base):
    page = Page(browser, base)
    try:
        page.goto_app()
        # The frame is up. Syeve then arrives in the background. The product will do this
        # itself; until then the test requests the stand-in so the budget is measured against
        # a visit that actually downloaded it.
        page.page.evaluate(
            "async (path) => { await (await fetch(path)).arrayBuffer() }",
            SYEVE_PATH,
        )
        nav = page.navigation()
        assert nav is not None, "no navigation timing for the first document"
        assert nav["transferSize"] > 0, "first document was not actually transferred"
        assert nav["transferSize"] < FIRST_BURST, (
            f"first document wire size {nav['transferSize']} exceeds the "
            f"{FIRST_BURST}-byte first burst (headers included). "
            f"This is the document, not the visit: Syeve and the wasm sit outside it."
        )
        by_url = {}
        for response in page.responses:
            url = response.url
            if urlparse(url).netloc != urlparse(page.base).netloc:
                continue
            headers = {k.lower(): v for k, v in response.headers.items()}
            by_url.setdefault(url, []).append(headers)

        transferred = {}
        for entry in page.resources():
            path = urlparse(entry["name"]).path
            headers = by_url.get(entry["name"], [{}])[-1]
            record = {
                "path": path,
                "transferSize": entry["transferSize"],
                "encodedBodySize": entry["encodedBodySize"],
                "decodedBodySize": entry["decodedBodySize"],
                "content-encoding": headers.get("content-encoding", ""),
                "cache-control": headers.get("cache-control", ""),
            }
            transferred.setdefault(path, []).append(record)
            if code_path(entry["name"]) and entry["decodedBodySize"] > SHOULD_COMPRESS:
                assert headers.get("content-encoding") == "gzip", (
                    f"{path} is {entry['decodedBodySize']} bytes decoded and not gzipped"
                )
                assert entry["encodedBodySize"] < entry["decodedBodySize"] * 0.9, (
                    f"{path} barely compressed: encoded {entry['encodedBodySize']} "
                    f"decoded {entry['decodedBodySize']}"
                )
            if path.endswith(SHELL_SUFFIXES) or path.startswith("/assets/"):
                assert "immutable" in headers.get("cache-control", ""), (
                    f"{path} is shell and not cached forever: {headers.get('cache-control')}"
                )
            if path == "/" or path.endswith("/pipeline/app"):
                assert headers.get("cache-control") == "no-cache", headers

        doubles = {
            path: rows
            for path, rows in transferred.items()
            if code_path("http://x" + path)
            and sum(row["transferSize"] for row in rows) > SHOULD_COMPRESS
            and len(rows) > 1
        }
        assert not doubles, f"large assets fetched more than once: {json.dumps(doubles)}"

        wasm = [
            row
            for path, rows in transferred.items()
            if path.endswith(".wasm")
            for row in rows
        ]
        assert wasm, f"wasm was not in the resource timing: {list(transferred)}"
        syeve = transferred.get(SYEVE_PATH, [])
        assert len(syeve) == 1, f"Syeve fetched {len(syeve)} times on the first visit: {syeve}"
        assert syeve[0]["transferSize"] > FIRST_BURST, (
            f"Syeve's transfer ({syeve[0]['transferSize']} bytes) fit in the burst, "
            f"so the document check is no longer proven against it"
        )
        assert "immutable" in syeve[0]["cache-control"], syeve[0]
        visit = nav["transferSize"] + sum(
            row["transferSize"] for rows in transferred.values() for row in rows
        )
        # The visit is over the burst because it includes Syeve and the wasm. The assertion
        # above is only the document. Requiring the visit to fit would drop one of them.
        assert visit > FIRST_BURST, (
            f"first visit transfer {visit} fit in the burst; the document must fit, "
            f"and the visit (wasm + Syeve) must stay allowed to exceed it"
        )
        MEASUREMENTS["first_document"] = nav
        MEASUREMENTS["syeve"] = syeve[0]
        MEASUREMENTS["first_visit_transfer"] = visit
        MEASUREMENTS["resources"] = {
            path: rows for path, rows in sorted(transferred.items())
        }
        decoded = wasm[0]["decodedBodySize"]
        encoded = wasm[0]["encodedBodySize"]
        print(
            f"document transfer {nav['transferSize']} (burst {FIRST_BURST}); "
            f"wasm decoded {decoded} encoded {encoded}; "
            f"syeve transfer {syeve[0]['transferSize']}; visit {visit}"
        )
        assert decoded > FIRST_BURST or encoded > 0
    finally:
        page.close()


def test_webkit_starts_the_app_over_tls(webkit, tls_base, iphone):
    """iPhone Safari once got the page from the boss but never started the app (#15, when the
    boss spoke HTTP/2). WebKit as an iPhone, over TLS as the boss speaks it: the app starts on a
    first visit, and again on a second one in a new tab whose connections resume the session."""
    context = webkit.new_context(ignore_https_errors=True, **iphone)
    try:
        for visit in ("first", "second"):
            del RESUMED[:]
            page = context.new_page()
            page.goto(tls_base + "/pipeline/app", wait_until="domcontentloaded")
            page.wait_for_selector(f"a[href='/task/{TASK}']", timeout=30_000)
            MEASUREMENTS[f"webkit_tls_{visit}_visit_resumed"] = RESUMED[:]
            page.close()
        assert any(RESUMED), f"the second visit resumed no TLS session: {RESUMED}"
    finally:
        context.close()


# Every animation frame until the app starts, as the page would paint it. And the parsed document,
# which the app cannot start before: from the cache, the wasm can start ahead of the first frame.
RECORD_FRAMES = """
window.__btFrames = [];
const sample = () => {
    if (document.body?.hasAttribute("data-started")) return;
    if (document.body) window.__btFrames.push(document.body.innerText);
    requestAnimationFrame(sample);
};
requestAnimationFrame(sample);
document.addEventListener("DOMContentLoaded", () => window.__btFrames.push(document.body.innerText));
"""


def test_the_frame_is_painted_before_the_app(browsers, base):
    """Before the app, the page is already this route: header, nav, New Run. Not a blank body
    and not the wordmark by itself."""
    for name, (browser, device) in browsers.items():
        context = browser.new_context(**device)
        try:
            context.add_init_script(RECORD_FRAMES)
            page = context.new_page()
            page.goto(base + "/pipeline/app", wait_until="domcontentloaded")
            page.wait_for_selector(f"a[href='/task/{TASK}']", timeout=30_000)
            frames = page.evaluate("window.__btFrames")
            assert frames, f"{name}: no frame was sampled before the app started"
            painted = [text.strip() for text in frames if text.strip()]
            assert painted, f"{name}: nothing was painted before the app"
            for text in painted:
                assert text != "bettertest", f"{name}: wordmark only: {text!r}"
                assert "New Run" in text, f"{name}: frame was not the page: {text!r}"
            MEASUREMENTS[f"{name}_frames_before_app"] = len(painted)
        finally:
            context.close()


# Routes whose header the document can draw from the URL alone. A task's crumbs arrive with its
# snapshot, so only the mark, nav and account (the row that does not move) are compared there.
FRAME_ROUTES = [
    ("/pipeline/app", "pipeline"),
    ("/workers", "workers"),
    ("/settings", "settings"),
    ("/users", "users"),
    ("/login", "login"),
    (f"/task/{TASK}", "task"),
]
FRAME_WIDTHS = (1280, 390, 320)
# A few pixels: subpixel rounding and the font, not a row that jumped.
HEADER_TOLERANCE = 4

FRAME_BOXES = """() => {
    const box = (sel) => {
        const el = document.querySelector(sel);
        if (!el) return null;
        const r = el.getBoundingClientRect();
        return [r.x, r.y, r.width, r.height];
    };
    const root = document.documentElement;
    const width = Math.max(root.scrollWidth, document.body.scrollWidth);
    return {
        header: box("header"),
        home: box("header .home"),
        links: box("header nav.links"),
        account: box("header .links > .icon:last-child"),
        icons: document.querySelectorAll("header .links > .icon").length,
        text: document.body.innerText.replace(/\\s+/g, " ").trim(),
        scroll: width - root.clientWidth,
        flex: getComputedStyle(document.querySelector("header")).display,
    };
}"""


def boxes_near(before, after, keys):
    for key in keys:
        a, b = before[key], after[key]
        assert a is not None and b is not None, (key, a, b)
        for n, (x, y) in enumerate(zip(a, b)):
            assert abs(x - y) <= HEADER_TOLERANCE, (key, n, a, b)


def hold_wasm(page):
    """Never answers the wasm, until the returned list is continued."""
    held = []

    def intercept(route):
        held.append(route)

    page.route("**/*.wasm", intercept)
    return held


def release_wasm(held):
    while held:
        held.pop().continue_()


def wait_frame(page):
    page.wait_for_function(
        """() => {
            const header = document.querySelector("header");
            return header && getComputedStyle(header).display === "flex"
                && !document.body.hasAttribute("data-started")
                && document.fonts.status === "loaded";
        }""",
        timeout=15_000,
    )


def settled(page, kind):
    page.wait_for_selector("body[data-started] header .links > .icon:last-child", timeout=30_000)
    if kind == "pipeline":
        page.wait_for_selector(f"a[href='/task/{TASK}']", timeout=30_000)
    elif kind == "workers":
        page.wait_for_selector("text=No workers yet", timeout=30_000)
    elif kind == "settings":
        page.wait_for_selector("form.settings", timeout=30_000)
    elif kind == "users":
        page.wait_for_selector("form.add button.primary", timeout=30_000)
    elif kind == "login":
        page.wait_for_selector("form.login button.primary", timeout=30_000)
    elif kind == "task":
        page.wait_for_selector("text=shell-nav-marker", timeout=30_000)


def shot(page, directory, name):
    if not directory:
        return
    path = os.path.join(directory, name)
    page.screenshot(path=path, animations="disabled")


def test_the_frame_matches_the_app_before_wasm_loads(browser, webkit, playwright, base):
    """Hold the wasm so it never arrives. The document's frame is already the page, at a desktop
    width and at phone widths, in Chromium and in WebKit as an iPhone. Releasing the wasm mounts
    the app in that header, and nothing scrolls sideways."""
    shots = os.environ.get("BT_FRAME_SHOTS")
    if shots:
        os.makedirs(shots, exist_ok=True)
    iphone = playwright.devices["iPhone 15"]
    browsers = {"chromium": (browser, {}), "webkit": (webkit, iphone)}
    for name, (engine, device) in browsers.items():
        for width in FRAME_WIDTHS:
            options = dict(device)
            options["viewport"] = {"width": width, "height": 800}
            options["color_scheme"] = "dark"
            context = engine.new_context(**options)
            try:
                for path, kind in FRAME_ROUTES:
                    page = context.new_page()
                    held = hold_wasm(page)
                    try:
                        page.goto(base + path, wait_until="domcontentloaded")
                        wait_frame(page)
                        assert held, f"{name} {width} {path}: wasm was not held"
                        frame = page.evaluate(FRAME_BOXES)
                        assert frame["flex"] == "flex", frame
                        assert frame["icons"] == 6, frame
                        assert frame["account"] is not None, frame
                        assert frame["text"] and frame["text"] != "bettertest", frame["text"]
                        assert frame["scroll"] <= 0, (
                            f"{name} {width} {path}: frame scrolls sideways by {frame['scroll']}px"
                        )
                        if kind == "pipeline":
                            assert "New Run" in frame["text"], frame["text"]
                        elif kind == "login":
                            assert "Log In" in frame["text"], frame["text"]
                        # Words for what is coming, not grey bars that look like an empty grid, nor
                        # a form whose values are not in yet ("forever" for 30 days), nor one the
                        # boss may refuse this browser.
                        if kind != "login":
                            assert "Loading…" in frame["text"], frame["text"]
                            assert "<form" not in page.inner_html("main"), page.inner_html("main")
                        shot(page, shots, f"frame-{name}-{width}-{kind}.png")
                        release_wasm(held)
                        settled(page, kind)
                        app = page.evaluate(FRAME_BOXES)
                        assert app["scroll"] <= 0, (
                            f"{name} {width} {path}: app scrolls sideways by {app['scroll']}px"
                        )
                        keys = ["home", "links", "account"]
                        # A task's crumbs show up with its log, so on a phone the header grows
                        # downward. The mark, nav and account stay on the first row.
                        if kind != "task" or width > 640:
                            keys.append("header")
                        else:
                            assert abs(frame["header"][0] - app["header"][0]) <= HEADER_TOLERANCE
                            assert abs(frame["header"][1] - app["header"][1]) <= HEADER_TOLERANCE
                            assert abs(frame["header"][2] - app["header"][2]) <= HEADER_TOLERANCE
                        boxes_near(frame, app, keys)
                        shot(page, shots, f"app-{name}-{width}-{kind}.png")
                        MEASUREMENTS[f"frame_{name}_{width}_{kind}"] = {
                            "frame": frame["header"],
                            "app": app["header"],
                        }
                    finally:
                        release_wasm(held)
                        page.close()
            finally:
                context.close()


# What the document's script makes of a path before the wasm: a page the app has says it is
# loading, anything else that it is not found, and only a pipeline's frame keeps New Run.
FRAME_KINDS = [
    ("/pipeline/app", "Loading…"),
    ("/workers", "Loading…"),
    ("/settings", "Loading…"),
    ("/users", "Loading…"),
    (f"/task/{TASK}", "Loading…"),
    ("/pipeline/app/task_history/unit", "Loading…"),
    ("/pipeline/app/task_history", "Not found"),
    ("/nope", "Not found"),
    ("/pipeline", "Not found"),
    ("/pipeline/app/more", "Not found"),
    ("/task", "Not found"),
    ("/tasks/x", "Not found"),
    ("/workers/x", "Not found"),
    ("/login/x", "Not found"),
]


def test_the_frame_tells_pages_from_unknown_paths(browser, base):
    """Every path gets the document here, as the boss serves it for any page. The wasm never
    arrives, so what shows is the frame alone."""
    index = (DIST / "index.html").read_text()
    context = browser.new_context()
    try:
        for path, text in FRAME_KINDS:
            page = context.new_page()
            hold_wasm(page)
            page.route(
                base + path,
                lambda route: route.fulfill(body=index, content_type="text/html"),
            )
            page.goto(base + path, wait_until="domcontentloaded")
            main = page.inner_text("#frame-main").strip()
            assert main == text, (path, main)
            new_run = page.locator("#frame-context").count()
            assert new_run == (path == "/pipeline/app"), (path, new_run)
            page.close()
    finally:
        context.close()


def test_a_browser_that_cannot_start_the_app_says_why(browsers, base):
    """Rather than a blank page: the reason, on the page and to the boss."""
    BREAK_WASM.set()
    try:
        for name, (browser, device) in browsers.items():
            del STARTUP_ERRORS[:]
            context = browser.new_context(**device)
            try:
                page = context.new_page()
                page.goto(base + "/pipeline/app", wait_until="domcontentloaded")
                page.wait_for_selector("body[data-failed]", timeout=30_000)
                shown = page.inner_text("body")
                assert shown.startswith("bettertest could not start: "), f"{name}: {shown!r}"
                page.wait_for_timeout(500)
                assert STARTUP_ERRORS, f"{name}: the boss heard nothing"
                assert STARTUP_ERRORS[0] in shown, f"{name}: {STARTUP_ERRORS[0]!r} vs {shown!r}"
                MEASUREMENTS[f"{name}_startup_error"] = STARTUP_ERRORS[0]
            finally:
                context.close()
    finally:
        BREAK_WASM.clear()

def plotly_fetches(page):
    return [e for e in page.resources() if e["name"].endswith("/assets/plotly.v1.min.js")]


def first_visible_cells(page):
    """The topmost row each log table shows below its header, which scrolling moves. A table's
    own box takes in the rows clipped out of sight, so the figure's box is the window."""
    return page.page.evaluate(
        """() => {
            const box = document.querySelector('figure.view.wide .figure').getBoundingClientRect();
            return [...document.querySelectorAll('.table')].map(table => {
                const rows = [...table.querySelectorAll('.cell-text')]
                    .map(cell => [cell.getBoundingClientRect(), cell.textContent])
                    .filter(([r, text]) => text.includes(' line ') && r.top > box.top + 40 && r.bottom < box.bottom)
                    .sort((a, b) => a[0].top - b[0].top);
                return rows.length ? rows[0][1] : null;
            });
        }"""
    )


def test_views_draw_and_only_they_load_plotly(browser, base):
    page = Page(browser, base)
    try:
        page.goto_app()
        page.page.wait_for_timeout(300)
        assert not plotly_fetches(page), "the run grid, which has no views, loaded plotly"

        # The run's id opens its results, in the app: the views come with them.
        page.resources_since_clear()
        page.page.locator(f"a[href='/pipeline/app?run={RUN}']").first.click()
        page.page.wait_for_selector(".pielayer .slice path.surface")
        page.page.wait_for_selector(".barlayer .point path")
        page.page.wait_for_selector(".indicatorlayer text.number")
        page.page.wait_for_selector(".table .cell-text")
        assert page.shell_alive(), "opening the results reloaded the document"
        drawn = page.page.evaluate(
            """() => ({
                captions: [...document.querySelectorAll('figure.view figcaption')].map(c => c.textContent),
                slices: document.querySelectorAll('.pielayer .slice path.surface').length,
                bars: document.querySelectorAll('.barlayer .point path').length,
                number: document.querySelector('.indicatorlayer text.number').textContent,
                tables: document.querySelectorAll('.table').length,
                svgs: document.querySelectorAll('figure.view .figure .main-svg').length,
            })"""
        )
        MEASUREMENTS["views"] = drawn
        assert drawn["captions"] == [
            "tasks by state",
            "seconds per task",
            "tasks passed",
            "logs",
            "report",
        ], drawn
        assert drawn["slices"] == 3 and drawn["bars"] == 2 and drawn["tables"] == 2, drawn
        assert drawn["number"] == "16 / 16", drawn
        assert drawn["svgs"] >= 4, drawn

        # The report's own script ran, sandboxed: its origin is opaque, not the boss's.
        frame = page.page.frame_locator("figure.view iframe")
        report = frame.locator("#drawn").inner_text()
        assert report == "report drawn by its script in origin null", report

        # Each log scrolls by itself.
        assert first_visible_cells(page) == ["unit line 0", "e2e line 0"]
        logs = page.page.locator("figure.view.wide .figure").first
        logs.scroll_into_view_if_needed()
        box = logs.bounding_box()
        page.page.mouse.move(box["x"] + box["width"] / 4, box["y"] + box["height"] / 2)
        page.page.mouse.wheel(0, 400)
        page.page.wait_for_timeout(300)
        left, right = first_visible_cells(page)
        assert left != "unit line 0" and right == "e2e line 0", (left, right)

        fetched = plotly_fetches(page)
        assert len(fetched) == 1, f"plotly fetched {len(fetched)} times: {fetched}"
        headers = [r.headers for r in page.responses if r.url.endswith("/plotly.v1.min.js")][-1]
        assert headers.get("content-encoding") == "gzip", headers
        assert "immutable" in headers.get("cache-control", ""), headers
        MEASUREMENTS["plotly"] = fetched[0]
    finally:
        page.close()


# Added to every response, as a far boss's round trip, so waiting shows up as whole round trips
# and not as CPU time, which is a fraction of one.
ROUND_TRIP_MS = 1500


def test_the_grid_is_three_round_trips_away(browser, base):
    """A cold load shows the grid after three round trips: the document, then the shell (CSS, JS
    and wasm together, all named by the document), then the pipeline's snapshot. Anything the app
    asks for and waits on before it opens the stream is a fourth: on a phone far from the boss,
    a few hundred milliseconds of skeleton for nothing."""
    context = browser.new_context()
    try:
        page = context.new_page()
        cdp = context.new_cdp_session(page)
        cdp.send("Network.enable")
        cdp.send(
            "Network.emulateNetworkConditions",
            {
                "offline": False,
                "latency": ROUND_TRIP_MS,
                "downloadThroughput": -1,
                "uploadThroughput": -1,
            },
        )
        page.add_init_script(
            f"""(function check() {{
                if (document.querySelector("a[href='/task/{TASK}']")) window.gridAt = performance.now();
                else requestAnimationFrame(check);
            }})();"""
        )
        page.goto(base + "/pipeline/app", wait_until="commit")
        grid = page.wait_for_function("window.gridAt", timeout=60_000).json_value()
        trips = grid / ROUND_TRIP_MS
        MEASUREMENTS["cold_grid_round_trips"] = round(trips, 2)
        assert trips < 3.5, (
            f"the grid took {grid:.0f} ms, {trips:.2f} round trips of {ROUND_TRIP_MS} ms; "
            "the document, the shell and the snapshot are three"
        )
    finally:
        context.close()


def test_six_tabs_load_at_once(browser, base):
    """A browser opens six connections to the boss, for all its tabs, and a page holds one for its
    live stream. Six pipeline pages opened at once each get every pipeline's stream. The 12/7 QA
    found pages stuck on "Loading…" in a harness of frames: each page held its own pipeline's
    stream while it waited for a connection for every pipeline's, so six pages held all six and
    waited forever (the real boss, in eight frames: six grids that never got the other pipelines,
    one page stuck on "Loading…" and one never started)."""
    context = browser.new_context()
    streamed = set()
    try:
        pages = []
        for n in range(6):
            page = context.new_page()
            page.on(
                "response",
                lambda r, n=n: urlparse(r.url).path == "/api/events" and streamed.add(n),
            )
            pages.append(page)
        for page in pages:
            page.goto(base + "/pipeline/app", wait_until="commit")
        for page in pages:
            page.wait_for_selector(f"a[href='/task/{TASK}']", timeout=15_000)
        for _ in range(150):
            if len(streamed) == len(pages):
                break
            pages[0].wait_for_timeout(100)
        waiting = len(pages) - len(streamed)
        assert not waiting, f"{waiting} of {len(pages)} pages never got every pipeline's stream"
    finally:
        context.close()


# The workers page once its snapshot is in: the stand-in's has no workers. Until then it says
# "Loading…", in a paragraph of the same class.
NO_WORKERS = "main .empty:has-text('No workers yet')"


def test_a_tab_holds_one_stream_for_all_its_pages(browser, base):
    """The 12/8 QA found /workers on "Loading…" until a reload. A browser opens six connections to
    the boss for all its tabs, and pages left behind, hidden, held theirs: a tab that had shown the
    grid and the workers held two, so three such tabs left a fourth on "Loading…" for good. A tab
    holds one stream, for the workers and every pipeline. Four tabs that went from the grid to the
    workers and back, then a fifth opened on the workers, all load, with a connection to spare for
    what the pages fetch. The fifth's stream carries the workers and the pipelines from the start;
    going between the grid and the workers opens no stream again."""
    context = browser.new_context()
    try:
        pages = [context.new_page() for _ in range(5)]
        for n, page in enumerate(pages[:4]):
            try:
                page.goto(base + "/pipeline/app", timeout=10_000)
                page.wait_for_selector(f"a[href='/task/{TASK}']", timeout=10_000)
            except Exception:
                raise AssertionError(f"tab {n + 1} never showed the grid") from None
            for icon, ready in [("Workers", NO_WORKERS), ("Pipelines", f"a[href='/task/{TASK}']")]:
                page.locator(f'header .links > [aria-label="{icon}"]:visible').click()
                try:
                    page.wait_for_selector(ready, timeout=10_000)
                except Exception:
                    raise AssertionError(f"tab {n + 1}: {icon} stayed on Loading…") from None
        last = pages[4]
        streams = []
        last.on("request", lambda r: urlparse(r.url).path.endswith("/events") and streams.append(r.url))
        last.goto(base + "/workers")
        try:
            last.wait_for_selector(NO_WORKERS, timeout=10_000)
        except Exception:
            raise AssertionError("a fifth tab, on the workers, stayed on Loading…") from None
        # Back on the grid, then the workers again: the one stream feeds them both.
        for icon, ready in [("Pipelines", f"a[href='/task/{TASK}']"), ("Workers", NO_WORKERS)]:
            last.locator(f'header .links > [aria-label="{icon}"]:visible').click()
            last.wait_for_selector(ready, timeout=10_000)
        last.wait_for_timeout(300)
        got = [url.replace(base, "") for url in streams]
        assert got == ["/api/events?first=app"], f"the fifth tab followed {got}"
    finally:
        context.close()


def test_a_boss_without_pipelines_still_shows_its_workers(browser, base):
    """A boss just set up has no pipelines yet. The tab's stream still brings the workers, and `/`
    says there are no pipelines."""
    global FIRST, PIPELINES
    kept = FIRST, PIPELINES
    FIRST, PIPELINES = None, {}
    page = browser.new_page()
    try:
        page.goto(base + "/workers")
        page.wait_for_selector(NO_WORKERS, timeout=10_000)
        page.goto(base + "/")
        page.wait_for_selector("pre.notice:has-text('no pipelines')", timeout=10_000)
    finally:
        FIRST, PIPELINES = kept
        page.close()


def hide_tab(page, hidden):
    """Hides the tab or shows it again, as switching tabs does: headless browsers never hide one."""
    page.evaluate(
        """hidden => {
            Object.defineProperty(document, "hidden", { value: hidden, configurable: true });
            document.dispatchEvent(new Event("visibilitychange"));
        }""",
        hidden,
    )


def test_tabs_out_of_sight_let_go_of_their_streams(browser, base):
    """The 12/9 QA, with other tabs of the boss open, found /workers on "Loading…" for over 20s.
    Each tab held its page's stream whether anyone looked at it or not, and a browser opens six
    connections to the boss for all its tabs: six tabs in the background left a seventh unable to
    load at all. Out of sight, a tab lets go of its stream, and follows it again once shown."""
    context = browser.new_context()
    try:
        pages = [context.new_page() for _ in range(7)]
        for page in pages[:6]:
            page.goto(base + "/workers")
            page.wait_for_selector(NO_WORKERS, timeout=10_000)
            hide_tab(page, True)
        last = pages[6]
        try:
            last.goto(base + "/workers", timeout=5_000)
            last.wait_for_selector(NO_WORKERS, timeout=5_000)
        except Exception:
            raise AssertionError("with six tabs in the background, a seventh stayed on Loading…") from None
        streams = []
        pages[0].on("request", lambda r: "/api/events" in r.url and streams.append(r.url))
        hide_tab(pages[0], False)
        pages[0].wait_for_timeout(500)
        assert len(streams) == 1, f"a tab shown again opened its stream {len(streams)} times"
    finally:
        context.close()


def test_a_stream_that_says_nothing_is_opened_again(browser, base):
    """A stream that opens and then says nothing, not even the boss's ping every 15s, is dead: left
    half open by a network change, or never answered. The page used to wait on it forever, on
    "Loading…". After a minute of silence it opens the stream again, and shows what that says."""
    SILENT.add("/api/events")
    page = browser.new_page()
    streams = []
    page.on("request", lambda r: "/api/events" in r.url and streams.append(time.monotonic()))
    try:
        page.goto(base + "/workers")
        page.wait_for_selector(NO_WORKERS, timeout=80_000)
        assert len(streams) == 2, f"the page opened the stream {len(streams)} times"
        waited = streams[1] - streams[0]
        assert 59 < waited < 70, f"the page opened the stream again after {waited:.1f}s"
    finally:
        SILENT.discard("/api/events")
        page.close()


def test_the_grid_says_the_boss_went_unheard_until_it_is_heard_again(browser, base):
    """A stream that said its snapshot, then nothing for a minute, is opened again, and the grid
    says meanwhile that the boss went unheard. It kept saying so once the boss was heard again:
    only a switch to another pipeline took the notice away."""
    HUSHED.add("/api/events")
    page = browser.new_page()
    streams = []
    page.on("request", lambda r: "/api/events" in r.url and streams.append(r.url))
    unheard = page.locator("pre.notice:visible", has_text="has not been heard from")
    try:
        page.goto(base + "/pipeline/app")
        page.wait_for_selector(".grid .run >> visible=true")
        unheard.wait_for(timeout=80_000)
        unheard.wait_for(state="detached", timeout=10_000)
        assert len(streams) == 2, f"the page opened the stream {len(streams)} times"
    finally:
        HUSHED.discard("/api/events")
        page.close()


def test_a_page_loads_anew_once_its_boss_runs_another_build(browser, base):
    """A tab left open across a deploy ran its old app against the new boss, whose messages it may
    not read (the snapshot's runs changed shape on 12/13). Every live stream names the boss's
    build: a page running another loads anew, once, and runs the new one."""
    global BUILD
    built = BUILD
    page = browser.new_page()
    documents = []
    page.on("request", lambda r: r.resource_type == "document" and documents.append(r.url))
    try:
        page.goto(base + "/pipeline/app")
        page.wait_for_selector(f"a[href='/task/{TASK}']", timeout=10_000)
        # Its stream opened again (the boss restarted, or the tab came back into sight), same build.
        hide_tab(page, True)
        hide_tab(page, False)
        page.wait_for_timeout(500)
        assert documents == [base + "/pipeline/app"], documents
        BUILD = "fedcba9876543210"
        hide_tab(page, True)
        hide_tab(page, False)
        page.wait_for_selector(f"a[href='/task/{TASK}']", timeout=10_000)
        page.wait_for_timeout(1000)
        assert documents == [base + "/pipeline/app"] * 2, documents
    finally:
        BUILD = built
        page.close()


# What each file of frontend/assets holds, but the fonts and their licenses: served as immutable under
# its name, a file that changes has to change its name (.vN) too, or browsers keep the old one forever.
ASSETS = {
    "favicon-32.v1.png": "bffe4a5f84c86b4f2e2f41e16135725a2d9b6f893e39f392cbc374caa15b37a0",
    "ghostty-web-LICENSE.txt": "5eccd0eeca906db6d661b64dd05e1d4a4b2e49d37d43bbcfd2c8cce4d7832920",
    "ghostty-web.v1.umd.js": "5464be03cef979ca685ed8beb7a2afc3db42956ecc3c3e9528c63c728dc0a640",
    "plotly-LICENSE.txt": "8c45d9eaf50c2f72dd9c7ab9ef440788ba58a3538484b5c51c1f17d5128752e7",
    "plotly.v1.min.js": "ef721d3ac14d278279c9fbccf09ae00e764d79a6ddffe56a7d59ad0eac1bbca8",
}


def test_an_asset_that_changes_changes_its_name(_browser, _base):
    """A file of frontend/assets is cached forever under its name. Its content is pinned here, by
    name: a change has to come with a new name, and a new line here. A font's name holds the hash of
    its content (brand/fonts.py), and the stylesheet loads exactly the fonts there are, each with
    its license beside it."""
    import hashlib

    held = {
        file.name: hashlib.sha256(file.read_bytes()).hexdigest()
        for file in sorted((DIST.parent / "assets").iterdir())
    }
    fonts = {name: held.pop(name) for name in list(held) if name.endswith(".woff2")}
    for name, digest in fonts.items():
        role, named, _ = name.split(".")
        assert digest.startswith(named), f"{name} holds {digest}: run brand/build.sh"
        assert held.pop(f"{role}-OFL.txt", None), f"{name} has no license"
    loaded = re.findall(r"/assets/([^\"]+\.woff2)", (DIST.parent / "style.css").read_text())
    assert sorted(loaded) == sorted(fonts), f"style.css loads {loaded}, assets has {list(fonts)}"
    changed = sorted(name for name in held.keys() & ASSETS.keys() if held[name] != ASSETS[name])
    assert not changed, f"changed without a new name (.vN): {changed}"
    assert held.keys() == ASSETS.keys(), f"assets now: {held}"


TESTS = [
    test_the_frame_tells_pages_from_unknown_paths,
    test_a_page_loads_anew_once_its_boss_runs_another_build,
    test_an_asset_that_changes_changes_its_name,
    test_tabs_out_of_sight_let_go_of_their_streams,
    test_a_stream_that_says_nothing_is_opened_again,
    test_the_grid_says_the_boss_went_unheard_until_it_is_heard_again,
    test_a_tab_holds_one_stream_for_all_its_pages,
    test_a_boss_without_pipelines_still_shows_its_workers,
    test_six_tabs_load_at_once,
    test_views_draw_and_only_they_load_plotly,
    test_in_app_navigation_does_not_redownload_the_shell,
    test_back_and_forward_restore_the_page_without_a_shell_reload,
    test_repeat_visit_uses_the_cache_for_the_shell,
    test_transfer_sizes_stay_within_the_first_burst_rule,
    test_the_grid_is_three_round_trips_away,
]


def main(only=()):
    # The browser side runs in Playwright's image, which has no trunk.
    require_fresh_dist()
    server, base = start_server()
    tls_server, tls_base = start_server(tls=True)
    from playwright.sync_api import sync_playwright

    failed = 0

    def run(test, *args):
        nonlocal failed
        try:
            test(*args)
            print(f"PASS {test.__name__}")
        except Exception:
            failed += 1
            print(f"FAIL {test.__name__}")
            traceback.print_exc()

    wanted = set(only)
    try:
        with sync_playwright() as playwright:
            browser = playwright.chromium.launch(
                args=["--no-sandbox", "--disable-dev-shm-usage"],
            )
            webkit = playwright.webkit.launch()
            try:
                iphone = playwright.devices["iPhone 15"]
                def selected(test):
                    return not wanted or test.__name__ in wanted

                for test in TESTS:
                    if selected(test):
                        run(test, browser, base)
                # Plotly draws in WebKit as well: iPhone Safari is a browser the results page has.
                if selected(test_views_draw_and_only_they_load_plotly):
                    run(test_views_draw_and_only_they_load_plotly, webkit, base)
                if selected(test_webkit_starts_the_app_over_tls):
                    run(test_webkit_starts_the_app_over_tls, webkit, tls_base, iphone)
                both = {"chromium": (browser, {}), "webkit": (webkit, iphone)}
                if selected(test_the_frame_is_painted_before_the_app):
                    run(test_the_frame_is_painted_before_the_app, both, base)
                if selected(test_the_frame_matches_the_app_before_wasm_loads):
                    run(
                        test_the_frame_matches_the_app_before_wasm_loads,
                        browser,
                        webkit,
                        playwright,
                        base,
                    )
                if selected(test_a_browser_that_cannot_start_the_app_says_why):
                    run(test_a_browser_that_cannot_start_the_app_says_why, both, base)
            finally:
                browser.close()
                webkit.close()
    finally:
        server.shutdown()
        tls_server.shutdown()
    if MEASUREMENTS:
        print(
            "content-bytes",
            json.dumps(
                {
                    "pipeline_app_snapshot": len(PIPELINES["app"]),
                    "pipeline_docs_snapshot": len(PIPELINES["docs"]),
                    "task_snapshot": len(TASKS[TASK]),
                    "workers_snapshot": len(WORKERS),
                }
            ),
        )
        print("MEASUREMENTS")
        print(json.dumps(MEASUREMENTS, indent=2))
    if failed:
        raise SystemExit(f"{failed} shell test(s) failed")


if __name__ == "__main__":
    main(sys.argv[1:])
