"""Weeks: what waited for the owner, and why, in a round's file and counted.

`Telling` is Hatchling's side as `weeks_run` lives it, and tells more: each
night has how many things wait after it (`waits`) and what its report says of
what it dropped (`dropped`), made of each message (`answers`) and left out
(`left`), by the broker's own names; and a life's end has each thing that
waits (`waited`). What the rule counts, `waiting` and `asked`, is as it was.

It's a class of its own, and `weeks_run` stays as it was, since that code is
in the print of every round declared before: with another print they'd still
open, and no longer compare. What a round is lived with is fixed by its
commit.

`told` counts what waited, for whoever changes the memory. They may not see
what a life said, so it never prints a memory's words.
"""
import collections
import re

from . import weeks_round, weeks_run

# What's kept of each thing that waits, and of a night's report beside what
# `weeks_run` has of it, by the broker's names.
ITEM = ("kind", "state", "change", "why", "target", "fields", "proposed_by", "proposed_at", "evidence")
REPORT = ("dropped", "answers", "left")


class Telling(weeks_run.Hatchling):
    """`Hatchling`, and what waits for its owner after each night and at the
    end."""

    def waits(self):
        """Each thing that waits now, or None when that can't be read."""
        review = self.read(lambda: self.outcome("manage_review", "list", "listed"))
        return None if review is None else [item for item in review.get("items", []) if item.get("state") == "waiting"]

    def follow(self, last, others):
        followed = super().follow(last, others)
        self.report = followed[0] or {}
        return followed

    def day_ends(self):
        self.report = {}
        night, waits = super().day_ends(), self.waits()
        # What isn't in the report was none, wasn't applied, or its release
        # doesn't say it.
        return dict(night, waits=None if waits is None else len(waits), **{name: self.report[name] for name in REPORT if name in self.report})

    def measures(self):
        found, waits = super().measures(), self.waits()
        return dict(found, waited=None if waits is None else [{name: item[name] for name in ITEM if name in item} for item in waits])

    def unread(self):
        return dict(super().unread(), waited=None)


def reason(why):
    """The broker's own sentence in a `why`, which names nobody. The day the
    owner said it is left out and a number is #, so that like counts with
    like. The agent's reason may come after it, in its own words: nothing is
    told from there on, nor from the first mark that quotes."""
    said = re.split(r"The agent's reason:|[\"`\u2018\u201c\u201d\u201e\u00ab\u00bb]", why)[0]
    return re.sub(r"\d+", "#", re.sub(r"^You said so on .*?\. ", "", " ".join(said.split()))) or "(it gives no reason)"


def about(item):
    """What kind of change waits, and who asked for it: never its words."""
    return item["kind"] + (" in place of another" if item["kind"] == "remember" and item.get("target") else "") + (
        " from a chat" if item.get("proposed_by") == "chat" else " from the night")


def listed(counts):
    return ", ".join(f"{count} {name}" for name, count in sorted(counts.items(), key=lambda each: (-each[1], each[0])) if count)


def told(round_):
    """What waited in the lives of a round that count, as text. Not while
    more are to be lived: how much a side asks is part of the rule."""
    if round_.look != weeks_round.STOP and not round_.lost_too_many():
        round_.whole(round_.count)
    out = []
    for arm in round_.order:
        whys, unsaid, unknown = collections.defaultdict(collections.Counter), 0, 0
        nights = {name: collections.Counter() for name in REPORT}
        for record in round_.ended[arm].values():
            # One lived before this was kept says how many, and not why.
            if record.get("waited") is None:
                unsaid += sum((record["waiting"] or {}).values())
                unknown += record["waiting"] is None
            for item in record.get("waited") or ():
                whys[reason(item.get("why") or "")][about(item)] += 1
            for night in record["days"]:
                for name in ("dropped", "answers"):
                    nights[name].update(night.get(name) or {})
                nights["left"].update(one["why"] for one in night.get("left") or ())
        total = {why: sum(counts.values()) for why, counts in whys.items()}
        out.append(f"{arm}: {len(round_.ended[arm])} lives, {sum(total.values()) + unsaid} waiting at their ends")
        for why in sorted(whys, key=lambda why: (-total[why], why)):
            out.append(f"  {total[why]}: {why}\n    {listed(whys[why])}")
        if unsaid:
            out.append(f"  {unsaid}: the file doesn't say why")
        if unknown:
            out.append(f"  NOTE: what waited isn't known in {unknown} lives")
        out += [f"  its nights, {name}: {listed(counts)}" for name, counts in nights.items() if any(counts.values())]
    return "\n".join(out) + "\n"
