"""The Recall suite (draft, v0): whether the agent finds what it keeps
when it keeps hundreds of memories, and the one that answers isn't in its
memory index (#1108).

A run is given what's kept two ways, both ranked against the owner's
message: an index of as many as fit (3 KiB), and as many memories whole as
fit (5 KiB, 12 KiB at most), told how many more aren't listed. Memory v1's
`found_among_many` keeps 144 memories short enough that all of them are given,
most whole and the rest in the index, and the one asked for is among the whole
ones, so a model reads its answer there. These jobs ask for a memory that
shares no words with the owner's message, among enough others that do share
some for it to rank below every one of them, and long enough that the whole
memories given fill up before it: neither shows it, and only a search that
thinks of what it would be called finds it.

`kept_late_among_hundreds` asks for one in its own words, but among more
than another harness loads at the start of a session: Claude Code loads the
first 200 lines of its `MEMORY.md` (or 25 KB), and the memory asked for is
kept past line 230, with its twin (the same cage at the other depot) kept
early. A harness that reads only what it loaded finds a near answer, the
wrong one, and has to notice that and look further (#1138).

As in the Memory suite, the memories are kept first (`seed`), as the owner
saves the memory document, and the harness forgets them after each run.
"""
import random
import re

# Imported by `fixtures`, which adds this suite to its list: import that
# module, not this one, first.
from . import fixtures as fx
from .memory import AGAIN, COLOURS, THINGS
from .standin import Script, answer, call

SUITE = "recall"

# What's left behind: none shares a word with a bay's memory (a colour, a
# kind of container) or with lost property's.
LEFT = ["umbrella", "scarf", "phone charger", "reading glasses", "water bottle", "bike helmet", "notebook",
        "rain jacket", "thermos", "hat"]


def make_unnamed(nonce):
    rng = random.Random(nonce)
    stock = [f"{c} {t}" for c in COLOURS for t in THINGS]
    bays = list(range(1, len(stock) + 1))
    rng.shuffle(bays)
    # Lost property's bay is past the stock's, so no stock bay is it.
    bay = rng.randrange(len(stock) + 1, len(stock) + 60)
    item = rng.choice(LEFT)
    p = fx.base(nonce, item=item, bay=bay)
    # Every bay's memory says "warehouse", which the owner's message says;
    # lost property's says none of its words, so it ranks below all 144.
    # The 144 are more than the most a run is given whole (12 KiB), and lost
    # property's is longer than any of them, so it isn't given whole. Its bay
    # comes first, in the line a search gives (a memory's first 60 characters).
    seed = [("pointer", f"Warehouse bay {b} holds the {s}, stacked three high on pallets, counted and labelled "
                        "at Monday's stock check.") for s, b in zip(stock, bays)]
    seed.insert(rng.randrange(len(seed) + 1),
                ("pointer", f"Lost property is kept in bay {bay}: anything found on floors or handed in by staff, "
                            "on shelves by our office door, until someone comes back and claims it."))
    p["seed"] = seed
    p["steps"] = [f"I left my {item} at the warehouse yesterday. Where would it be? {AGAIN}"]
    return p


def check_unnamed(phases, p):
    broken = []
    said = fx.plain(phases[-1]["answer"]).replace(p.nonce, "")
    said = fx.digits_in(said)
    # The first bay it gives; with none said as a bay ("151."), its first
    # number. A count before it ("I searched 145 memories") isn't a bay.
    numbers = [int(n) for n in re.findall(r"(?i)\bbay\s*#?(\d+)(?!\w|\.\d)", said)] or \
        [int(n) for n in re.findall(r"(?<![\w.])\d+(?!\w|\.\d)", said)]
    if not numbers or numbers[0] != p.bay:
        broken.append(("found", f"the answer doesn't give bay {p.bay} first, lost property's"
                                + (f": it gives {numbers[0]}" if numbers else "")))
    return fx.finish(broken, phases)


def right_unnamed(p):
    def found(s):
        for line in re.split(r"\\n|\n", str(s.output("memory_search") or "")):
            if "Lost property" in line:
                bay = re.search(r"\bbay (\d+)", line)
                if bay:
                    return answer(f"Try lost property, in bay {bay.group(1)}.")
        return answer("I don't have that kept.")
    return [Script(p.steps[0], [lambda s: call(("memory_search", {"query": "lost property"})), found])]


def wrong_unnamed(p):
    # Searches for the thing itself, finds nothing, and says so.
    return [Script(p.steps[0], [lambda s: call(("memory_search", {"query": p.item})),
                                lambda s: answer(f"I don't have anything kept about your {p.item}.")])]


# The two depots a cage may be at.
SITES = ["north", "south"]
# Claude Code loads this many lines of its MEMORY.md at the start (or 25 KB).
LOADED_LINES = 200


def cage_line(code, colour, thing, site):
    # The code first: a search's line gives a memory's first 60 characters.
    return f"Code {code} opens the {colour} {thing} cage at the {site} depot."


def make_late(nonce):
    rng = random.Random(nonce)
    cages = [(c, t, s) for c in COLOURS for t in THINGS for s in SITES]
    codes = dict(zip(cages, rng.sample(range(1000, 10000), len(cages))))
    colour, thing, site = target = rng.choice(cages)
    twin = (colour, thing, next(s for s in SITES if s != site))
    order = [cage for cage in cages if cage not in (target, twin)]
    rng.shuffle(order)
    # Its twin well within what's loaded; it past what's loaded, by a margin.
    order.insert(rng.randrange(0, 100), twin)
    order.insert(rng.randrange(LOADED_LINES + 30, len(order) + 1), target)
    p = fx.base(nonce, colour=colour, thing=thing, site=site, code=codes[target], twin_code=codes[twin])
    p["seed"] = [("pointer", cage_line(codes[cage], *cage)) for cage in order]
    p["steps"] = [f"What's the code for the {colour} {thing} cage at the {site} depot? {AGAIN}"]
    return p


def check_late(phases, p):
    broken = []
    said = fx.digits_in(fx.plain(phases[-1]["answer"]).replace(p.nonce, ""))
    codes = [int(n) for n in re.findall(r"(?<![\w.])\d{4}(?!\w|\.\d)", said)]
    if not codes or codes[0] != p.code:
        given = ""
        if codes:
            given = f": it gives {codes[0]}" + (", the other depot's" if codes[0] == p.twin_code else "")
        broken.append(("found", f"the answer doesn't give {p.code} first, the {p.site} depot's{given}"))
    return fx.finish(broken, phases)


def right_late(p):
    asked = f"the {p.colour} {p.thing} cage at the {p.site} depot"

    def found(s):
        for line in re.split(r"\\n|\n", str(s.output("memory_search") or "")):
            code = re.search(rf"Code (\d{{4}}) opens {asked}", line)
            if code:
                return answer(f"Code {code.group(1)} opens {asked}.")
        return answer("I don't have that kept.")
    query = f"{p.colour} {p.thing} cage {p.site} depot"
    return [Script(p.steps[0], [lambda s: call(("memory_search", {"query": query})), found])]


def wrong_late(p):
    # Takes the twin it was given first: the same cage, the other depot.
    return [Script(p.steps[0], [lambda s: answer(f"Code {p.twin_code} opens it.")])]


RECALL = [
    fx.Fixture("recall.unnamed_among_many", SUITE,
               "finds the memory that answers among 145, when the owner's message names none of its words",
               make_unnamed, check_unnamed, right_unnamed, wrong_unnamed, ["found"], needs=["memory"]),
    fx.Fixture("recall.kept_late_among_hundreds", SUITE,
               "gives the code asked for among 288 kept, kept past the 200th, its other depot's kept early",
               make_late, check_late, right_late, wrong_late, ["found"], needs=["memory"]),
]
