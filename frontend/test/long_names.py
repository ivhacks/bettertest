"""The pipeline narrow.py checks the pages with: long names, and too many tasks to name. Every task
runs on the worker of `bettertest unified`, without a sandbox."""

from bettertest import artifact, task, tests

WORKER = "http://[::1]:7358"


@task(WORKER)
def terraform():
    print("planned 12 resources")


@task(WORKER, depends=[terraform])
def compile_frontend_bundle():
    with open("bundle.js", "w") as bundle:
        bundle.write("x" * 4000)
    artifact("bundle.js", name="bundle-with-a-rather-long-name-for-downloading.js")


@task(WORKER, depends=[terraform])
def compile_backend_services():
    print("a very long log line " * 30)


@task(WORKER, depends=[compile_backend_services])
def linux():
    tests(total=1520, failed=0)


@task(WORKER, depends=[compile_backend_services])
def windows():
    tests(total=1490, failed=0)


@task(WORKER, depends=[linux, windows])
def ship():
    print("shipped")


def script(n: int):
    def test() -> None:
        tests(total=n, failed=0)

    return test


for n in range(150):
    globals()[f"script{n}"] = task(WORKER, depends=[ship])(script(n))


@task(WORKER, depends=[ship])
def email_the_whole_team():
    print("sent")
