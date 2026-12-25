import random
import time

from bettertest import Labels, task


class Label(Labels):
    x86 = "x86"


X86 = [Label.x86]


def take_a_while(name: str) -> None:
    delay = random.random() * 2
    print(f"{name} takes {delay:.1f}s")
    time.sleep(delay)


# These depend on nothing, so they run at the same time (as many as the worker takes:
# worker --tasks).
@task(labels=X86)
def first():
    take_a_while("first")


@task(labels=X86)
def second():
    take_a_while("second")


@task(labels=X86)
def third():
    take_a_while("third")


# It starts once `first` and `second` have passed, whatever `third` is doing.
@task(labels=X86, depends=[first, second])
def last():
    take_a_while("last")
