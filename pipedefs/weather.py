import subprocess

from bettertest import Labels, task


class Label(Labels):
    x86 = "x86"


@task(labels=[Label.x86])
def weather():
    subprocess.run(["curl", "-s", "wttr.in"], check=True)
