"""Weeks: which of its lists of questions a round has, and that list in
place while the round is declared, lived, read or compared.

`weeks` with `weeks_exam` is the first list, `weeks_two` with
`weeks_two_exam` the second. `weeks_round` takes lives and exam from the
modules it names `lives` and `exam`, and those are what's changed here, for a
while, as `lost_list` does with `lost`. `weeks`, `weeks_exam` and
`weeks_round` stay as they were before there was a second list, to the
letter: the prints of rounds, and of trials of lost facts, have their code in
them, and only so do those declared earlier still open, and compare.

A round's list is in its first line (`questions`; one that doesn't say has
the first) and in its print, which is made of the list in place. So one
that's opened with the other list in place is refused.
"""
import contextlib
import json
import os
import tempfile

from . import weeks, weeks_exam, weeks_round, weeks_two, weeks_two_exam

LISTS = {1: (weeks, weeks_exam), 2: (weeks_two, weeks_two_exam)}


@contextlib.contextmanager
def placed(number):
    """`weeks_round` with the list `number` in place."""
    before = weeks_round.lives, weeks_round.exam
    weeks_round.lives, weeks_round.exam = LISTS[number]
    try:
        yield
    finally:
        weeks_round.lives, weeks_round.exam = before


def declare(number, path, *of_it, **more):
    """`weeks_round.declare`, with the list `number`, which its line says."""
    if os.path.exists(path):
        raise weeks_round.NotARound(f"{path} is there already: a round has a file of its own")
    with placed(number), tempfile.TemporaryDirectory() as folder:
        # Its line is made there, as it always was, and put here with the
        # list in it: that function can't be told of one.
        made = os.path.join(folder, "declared")
        weeks_round.declare(made, *of_it, **more)
        with open(made, "rb") as file:
            line = json.loads(file.readline())
    return weeks_round.add(path, dict(line, questions=number))


def of(path):
    """The number of the list that the round in `path` was declared with."""
    with open(path, "rb") as file:
        try:
            first = json.loads(file.readline())
        except ValueError:
            first = None
    number = first.get("questions", 1) if isinstance(first, dict) else 1
    # `True` is no 1 here.
    if type(number) is not int or number not in LISTS:
        raise weeks_round.NotARound(f"it was declared with a list of questions this harness doesn't have: {number!r}")
    return number
