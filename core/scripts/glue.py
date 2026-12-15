# Python's half of the language boundary. The binary spawns this with the library, then the
# pipedef, on stdin (nothing is importable from disk), to parse the pipedef, start its tasks, or
# draw its views. A pipedef's `from bettertest import ...` works because the library is planted
# first.
import atexit
import json
import os
import signal
import socket
import sys
import threading
import types

library = types.ModuleType("bettertest")
exec(json.loads(sys.stdin.readline()), library.__dict__)
sys.modules["bettertest"] = library

command = sys.argv[1]
if command != "start":
    # Stdout carries the answer, after a view's questions for the boss, so the pipedef's prints go
    # to stderr. Set before the pipedef runs: its top level may print too.
    sys.stdout = sys.stderr
else:
    # A worker forks each task from one python that ran the pipedef: starting python and running
    # a pipedef of a thousand tasks took longer than many tasks do. Its top level prints to nobody.
    nobody = os.open(os.devnull, os.O_RDWR)
    os.dup2(nobody, 1)
    os.dup2(nobody, 2)

pipedef = types.ModuleType("pipedef")
try:
    # Compiling under a file name makes tracebacks point at the pipedef rather than at this script.
    exec(compile(json.loads(sys.stdin.readline()), "pipedef.py", "exec"), pipedef.__dict__)
    broken = None
except BaseException as e:
    # Every task of the worker's raises it.
    broken = e
if command != "start":
    # One line too, because views go on reading stdin: the boss's answers to log().
    library._run = json.loads(sys.stdin.readline())["run"]
    if broken:
        raise broken
    answer = library.dump_json if command == "parse" else library.views_json
    print(answer(pipedef.__dict__), file=sys.__stdout__)
else:
    signal.signal(signal.SIGCHLD, signal.SIG_IGN)
    for line in sys.stdin:
        if os.fork() == 0:
            break
    else:
        sys.exit()
    # A process group, killed once over, that tells the worker the task's exit code (only a parent
    # learns it), and passes on its stdout and stderr: a connection to the worker each.
    signal.signal(signal.SIGCHLD, signal.SIG_DFL)
    os.setpgid(0, 0)
    # Other tasks' requests come there, and held open it would hide python dying from the worker.
    os.dup2(nobody, 0)
    sys.stdin = open(os.devnull)
    payload = json.loads(line)
    os.chdir(payload["files"]["dir"])
    channels = [socket.socket(socket.AF_UNIX) for _ in range(3)]
    for channel in channels:
        channel.connect("s")
    task = os.fork()
    if task:
        code = max(-1, os.waitstatus_to_exitcode(os.waitpid(task, 0)[1]))
        channels[0].sendall(f"{code}\n".encode())
        # What the task left running would hold its stdout open: the group goes with it, this
        # process too.
        os.killpg(0, signal.SIGKILL)
    for fd, channel in enumerate(channels):
        if fd:
            os.dup2(channel.fileno(), fd)
        channel.close()
    os.chdir("src")
    if broken:
        raise broken
    library._target = payload["target"]
    library._files = payload["files"]
    stage, task = payload["task"]
    getattr(getattr(pipedef, stage), task)()
    # sys.exit frees each object, copying shared pages: most of a task. Its threads and atexit
    # still run.
    threading._shutdown()
    atexit._run_exitfuncs()
    os._exit(0)
