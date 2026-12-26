"""The pipeline narrow.py checks the pages with: long names, and too many tasks to name. Every task
runs on the worker of `bettertest unified`, without a sandbox: they ask for the label of this
machine's architecture, which that worker has."""

import platform

from bettertest import Labels, artifact, task


class Label(Labels):
    x86 = "x86"
    arm = "arm"


HERE = [Label.arm if platform.machine() == "aarch64" else Label.x86]


@task(labels=HERE)
def terraform():
    print("planned 12 resources")


@task(labels=HERE, depends=[terraform])
def compile_frontend_bundle():
    with open("bundle.js", "w") as bundle:
        bundle.write("x" * 4000)
    artifact("bundle.js", name="bundle-with-a-rather-long-name-for-downloading.js")


@task(labels=HERE, depends=[terraform])
def compile_backend_services():
    print("a very long log line " * 30)


@task(labels=HERE, depends=[compile_backend_services])
def linux():
    print("linux ok")


@task(labels=HERE, depends=[compile_backend_services])
def windows():
    print("windows ok")


@task(labels=HERE, depends=[linux, windows])
def ship():
    print("shipped")


def script(n: int):
    def test() -> None:
        print(f"script {n} ok")

    return test


for n in range(150):
    globals()[f"script{n}"] = task(labels=HERE, depends=[ship])(script(n))


@task(labels=HERE, depends=[ship])
def email_the_whole_team():
    print("sent")
