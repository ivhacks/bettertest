from pathlib import Path

from bettertest import Labels, artifact, copy, depends, run, task


class Label(Labels):
    x86 = "x86"


# A docker image name. The worker pulls it; the pipedef does not name a host.
IMAGE = "alpine"


@task(image=IMAGE, labels=[Label.x86])
def release():
    run("cp /etc/alpine-release /tmp/release.txt")
    artifact("/tmp/release.txt", name="release.txt")


# It starts once `release` has passed, and gets the file it published.
@task(image=IMAGE, labels=[Label.x86])
def same_release(published: Path = depends(release)):
    copy(published, "/tmp/release.txt")
    run("diff /tmp/release.txt /etc/alpine-release && cat /tmp/release.txt")
