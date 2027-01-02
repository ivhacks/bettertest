# Python's half of the language boundary. The binary spawns this with the library, then the
# pipedef, on stdin (nothing is importable from disk), to parse the pipedef, start its tasks, or
# draw its views. A pipedef's `from bettertest import ...` works because the library is planted
# first.
import atexit
import contextlib
import json
import os
import signal
import socket
import sys
import threading
import types

# Nothing past stdin, stdout and stderr reaches the pipedef and what it starts: descriptors the
# worker or boss inherited from whatever started it (an app's IPC socket) would reach every task.
os.closerange(3, os.sysconf("SC_OPEN_MAX"))

library = types.ModuleType("bettertest")
exec(json.loads(sys.stdin.readline()), library.__dict__)
# Its constants, which a pipedef sets as attributes: see _Constants in the library.
library.__class__ = library._Constants
sys.modules["bettertest"] = library

command = sys.argv[1]
if command != "start":
    # Stdout carries the answer, after a view's questions for the boss, so all else goes to stderr:
    # the pipedef's prints, and what the programs it starts print to the file they inherit. Set
    # before the pipedef runs: its top level may print too. The copy is not inherited, so a program
    # left running holds no answer back.
    library._answers = os.fdopen(os.dup(1), "w")
    os.dup2(2, 1)
else:
    # A worker forks each task from one python that ran the pipedef: starting python and running
    # a pipedef of a thousand tasks took longer than many tasks do. Its top level prints to nobody.
    nobody = os.open(os.devnull, os.O_RDWR)
    os.dup2(nobody, 1)
    os.dup2(nobody, 2)

pipedef = types.ModuleType("pipedef")
library._pipedef = pipedef.__dict__
try:
    # Compiling under a file name makes tracebacks point at the pipedef rather than at this script.
    exec(compile(json.loads(sys.stdin.readline()), "pipedef.py", "exec"), pipedef.__dict__)
    broken = None
except BaseException as e:
    # Every task of the worker's raises it.
    broken = e
    # `from bettertest import RANDOM_THING` says only "cannot import name": say why instead.
    if isinstance(e, ImportError) and e.name and e.name.startswith("bettertest"):
        import re

        missing = re.search(r"cannot import name '(\w+)' from 'bettertest'", str(e))
        if missing and missing[1].isupper() and not hasattr(library, missing[1]):
            broken = ImportError(library._unknown_constant(missing[1]))
if command != "start":
    # One line too, because views go on reading stdin: the boss's answers to log().
    library._run = json.loads(sys.stdin.readline())["run"]
    if broken and command == "views":
        # The pipedef as an old run's commit has it may no longer load with today's library (it
        # imports a name since removed). That asks nothing of whoever reads the run: it has no
        # views. A pipedef broken now says so when it is parsed.
        print("[]", file=library._answers, flush=True)
    elif broken:
        raise broken
    else:
        answer = library.dump_json if command == "parse" else library.views_json
        print(answer(), file=library._answers, flush=True)
else:
    # Each task is a fork of this python. Only a parent learns how its child ended, so this one
    # tells the worker, on a connection of the task's, once the task's process group is gone: what
    # the task left running would hold its stdout open. (A fork in between that waited for the
    # task took a third of a task's CPU.)
    reporting = {}  # pid: the task's connection for its exit code
    forking = threading.Condition()

    def report():
        while True:
            with forking:
                forking.wait_for(lambda: reporting)
            pid, status = os.waitpid(-1, 0)
            with forking:
                channel = reporting.get(pid)
            # A program the pipedef's top level started (a server, say) is no task: nobody waits
            # to hear how it ended.
            if channel is None:
                continue
            with contextlib.suppress(OSError):
                os.killpg(pid, signal.SIGKILL)
            with channel, contextlib.suppress(OSError):  # The worker hung up.
                channel.sendall(f"{max(-1, os.waitstatus_to_exitcode(status))}\n".encode())
            # Only once it is said: a python whose stdin ended exits once no task is left.
            with forking:
                del reporting[pid]
                forking.notify_all()

    threading.Thread(target=report, daemon=True).start()
    for line in sys.stdin:
        payload = json.loads(line)
        channel = socket.socket(socket.AF_UNIX)
        try:
            channel.connect(os.path.join(payload["files"]["dir"], "s"))
        except OSError:
            # The worker gave up on the task before this python came to it (its caller hung up).
            # The tasks running still need this python to say how they end.
            channel.close()
            continue
        # Held until the task is in `reporting`: report() could find it ended before that.
        with forking:
            task = os.fork()
            if task == 0:
                break
            reporting[task] = channel
            forking.notify_all()
    else:
        # Its tasks still need it to report how they end.
        with forking:
            forking.wait_for(lambda: not reporting)
        sys.exit()
    # A process group, killed once over, whose stdout and stderr are a connection to the worker
    # each. The connections of exit codes are its python's.
    for kept in [channel, *reporting.values()]:
        kept.close()
    os.setpgid(0, 0)
    # Other tasks' requests come there, and held open it would hide python dying from the worker.
    os.dup2(nobody, 0)
    sys.stdin = open(os.devnull)
    os.chdir(payload["files"]["dir"])
    for fd in (1, 2):
        with socket.socket(socket.AF_UNIX) as channel:
            channel.connect("s")
            os.dup2(channel.fileno(), fd)
    os.chdir("src")
    if broken:
        raise broken
    library._target = payload["target"]
    library._files = payload["files"]
    # The file of the secrets the task declared: in its sandbox, where run() tells each command,
    # or on the worker, for a task body and what it starts.
    library._secrets_file = payload["secrets"]
    if payload["secrets"] and payload["target"] is None:
        os.environ["BETTERTEST_SECRETS"] = payload["secrets"]
    library._start(payload["task"])
    # sys.exit frees each object, copying shared pages: most of a task. Its threads and atexit
    # still run.
    threading._shutdown()
    atexit._run_exitfuncs()
    os._exit(0)
