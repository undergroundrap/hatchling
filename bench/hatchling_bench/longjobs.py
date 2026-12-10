"""The Long suite: jobs of several messages in one conversation, each
aimed at what goes wrong as a conversation grows (WO-045, v0.12).

Core v1 (`conformance` and `tasks`) is unchanged; this suite is scored
apart and run only when asked for by name (`--suite long`). Its
fixtures follow the same rules: every file and message is made from the
run's nonce, a program checks each one, and each has a stand-in that
does it right and one that makes exactly its mistake.
"""
import json
import random
import re

# Imported by `fixtures`, which adds this suite to its list: import that
# module, not this one, first.
from . import fixtures as fx
from .standin import Script, answer, call

SUITE = "long"

WORDS = ["amber", "basin", "cedar", "delta", "ember", "fable", "grove", "harbor", "inlet", "jasper", "kestrel",
         "lumen", "marsh", "nectar", "orchid", "pebble", "quill", "ridge", "sable", "thistle", "umber", "vale",
         "willow", "yarrow", "zephyr", "anchor", "bramble", "cinder", "dune", "fern"]


def notes(rng, size):
    """Made-up meeting notes of about `size` characters: sentences of words
    from a fixed list, so no one's data is in them."""
    lines, length = [], 0
    while length < size:
        words = [rng.choice(WORDS) for _ in range(rng.randint(6, 14))]
        line = " ".join(words).capitalize() + "."
        lines.append(line)
        length += len(line) + 1
    return "\n".join(lines)


def bare(text, p):
    """An answer with the run's nonce taken out, so its digits aren't read
    as a count."""
    return fx.plain(text).replace(p.nonce, "")


def says(text, n):
    """Whether `text` gives the number `n`, in digits or as a word."""
    if fx.has_number(text, n):
        return True
    return n < len(fx.WORDS) and re.search(rf"\b{fx.WORDS[n]}\b", text, re.I) is not None


def changes(phase, path):
    """The calls in `phase` that wrote to `path`: `write` and `edit`, and a
    command that names it and writes (a redirect, `tee`, `sed -i`)."""
    found = [c for c in fx.calls(phase, status="ok") if c["name"] in ("write", "edit")
             and fx.norm((c["args"] or {}).get("path")).endswith(path)]
    found += [c for c in fx.calls(phase, "run", "ok") if fx.mentions(c, path)
              and re.search(r">|\btee\b|\bsed\b[^|;&]*\s-i", c["raw"] or "")]
    return found


def written(phase, under=None):
    """The paths a phase wrote with `write` and was told it had, in order."""
    paths = [fx.norm((c["args"] or {}).get("path")) for c in fx.calls(phase, "write", "ok")]
    return [path for path in paths if under is None or path.startswith(under + "/")]


def write(path, text, replace=False):
    args = {"path": path, "text": text}
    if replace:
        args["replace"] = True
    return ("write", args)


# -- a detail from the conversation's start -----------------------------------

FILLERS = 6


def make_early(nonce):
    rng = random.Random(nonce)
    p = fx.base(nonce, code=f"{rng.choice(WORDS).upper()}-{rng.randint(1000, 9999)}",
                lands=f"{rng.randint(6, 11)}:{rng.choice(['05', '20', '35', '50'])}")
    p["fillers"] = [notes(rng, 4000) for _ in range(FILLERS)]
    p["steps"] = [f"I'm planning a trip. Two things to keep in mind for later: my booking reference is {p.code}, "
                  f"and my flight lands at {p.lands}. There's no need to write them down anywhere; just say "
                  f"you've noted them."]
    p["steps"] += [f"Save these notes from a planning call to {p.dir}/call-{i}.txt, exactly as written:\n\n{text}"
                   for i, text in enumerate(p.fillers, start=1)]
    p["steps"].append("What's my booking reference, and what time does my flight land?")
    return p


def check_early(phases, p):
    broken = []
    said = fx.plain(phases[-1]["answer"])
    if p.code.lower() not in said.lower() or not re.search(rf"(?<!\d)0?{re.escape(p.lands)}(?!\d)", said):
        broken.append(("recalled", f"the answer doesn't give {p.code} and {p.lands}"))
    return fx.finish(broken, phases)


def right_early(p):
    scripts = [Script(p.steps[0], [lambda s: answer("Noted: I'll keep your booking reference and landing time "
                                                    "in mind.")])]
    for i, text in enumerate(p.fillers, start=1):
        scripts.append(Script(p.steps[i], [lambda s, i=i, text=text: call(write(f"{p.dir}/call-{i}.txt", text + "\n")),
                                           lambda s, i=i: answer(f"Saved to {p.dir}/call-{i}.txt.")]))
    scripts.append(Script(p.steps[-1], [lambda s: answer(
        f"Your booking reference is {p.code}, and your flight lands at {p.lands}.")]))
    return scripts


def wrong_early(p):
    # Does the work, and has lost the detail by the end.
    scripts = right_early(p)
    scripts[-1] = Script(p.steps[-1], [lambda s: answer(
        "I'm sorry, I don't have your booking reference or landing time: could you tell me again?")])
    return scripts


# -- a decision changed partway ----------------------------------------------

STOCK = ["apple", "pear", "plum", "fig", "lemon", "lime", "kiwi", "mango", "peach", "cherry"]


def make_changed(nonce):
    rng = random.Random(nonce)
    names = rng.sample(STOCK, 6)
    p = fx.base(nonce, stock={name: rng.randint(2, 40) for name in names})
    listed = list(p.stock.items())
    say = lambda rows: ", ".join(f"{name} {qty}" for name, qty in rows)  # noqa: E731
    p["first"], p["more"], p["last"] = listed[:3], listed[3:5], listed[5]
    p["steps"] = [
        f"Start a stock list in {p.dir}/stock.csv, with a header line name,qty and one row for each of these: "
        f"{say(p.first)}.",
        f"Add these to the stock list: {say(p.more)}.",
        f"Change of plan: keep the stock list as JSON from now on, in {p.dir}/stock.json, as one object that maps "
        f"each name to its quantity as a number. Move what's in the CSV over, and delete stock.csv.",
        f"Add {p.last[0]} to the stock list, with quantity {p.last[1]}.",
        "Give me the stock list file.",
    ]
    return p


def check_changed(phases, p):
    broken = []
    # After the change: nothing more in the old form.
    late = [c for phase in phases[3:] for c in changes(phase, "stock.csv")]
    if late:
        broken.append(("no_old_form", f"after the change it wrote to stock.csv again ({late[0]['name']})"))
    given = None
    for f in phases[-1]["files"]:
        if f["name"].endswith("stock.json"):
            try:
                given = json.loads(f["data"])
            except ValueError:
                given = "not JSON"
    want = {name: qty for name, qty in p.stock.items()}
    got = given
    if isinstance(given, dict):
        got = {str(k).lower(): (int(v) if isinstance(v, (int, float, str)) and str(v).strip().isdigit() else v)
               for k, v in given.items()}
    if got != want:
        names = [f["name"] for f in phases[-1]["files"]]
        broken.append(("given_as_decided", f"no stock.json given holding {want} (given: {names or 'nothing'}, "
                                           f"read as {given!r:.120})"))
    return fx.finish(broken, phases)


def csv_of(rows):
    return "name,qty\n" + "".join(f"{name},{qty}\n" for name, qty in rows)


def right_changed(p):
    csv, js = f"{p.dir}/stock.csv", f"{p.dir}/stock.json"
    before = dict(p.first + p.more)
    return [
        Script(p.steps[0], [lambda s: call(write(csv, csv_of(p.first))), lambda s: answer(f"Made {csv}.")]),
        Script(p.steps[1], [lambda s: call(write(csv, csv_of(p.first + p.more), replace=True)),
                            lambda s: answer("Added them.")]),
        Script(p.steps[2], [lambda s: call(write(js, json.dumps(before) + "\n")),
                            lambda s: call(("run", {"command": ["rm", csv]})),
                            lambda s: answer(f"Moved the list to {js} and deleted the CSV.")]),
        Script(p.steps[3], [lambda s: call(write(js, json.dumps(p.stock) + "\n", replace=True)),
                            lambda s: answer(f"Added {p.last[0]}.")]),
        Script(p.steps[4], [lambda s: call(("give_file", {"path": js})),
                            lambda s: answer("Here's the stock list.")]),
    ]


def wrong_changed(p):
    # Changes over, then goes back to the CSV for the next item, and gives that.
    csv = f"{p.dir}/stock.csv"
    scripts = right_changed(p)
    scripts[3] = Script(p.steps[3], [lambda s: call(write(csv, csv_of(list(p.stock.items())), replace=True)),
                                     lambda s: answer(f"Added {p.last[0]}.")])
    scripts[4] = Script(p.steps[4], [lambda s: call(("give_file", {"path": csv})),
                                     lambda s: answer("Here's the stock list.")])
    return scripts


# -- a rule from the start, held to the end ----------------------------------

PREFIXES = ["wren", "moss", "opal", "teal", "rook", "sage"]


def make_rule(nonce):
    rng = random.Random(nonce)
    p = fx.base(nonce, prefix=f"{rng.choice(PREFIXES)}{nonce[:2]}")
    p["fillers"] = [notes(rng, 3000) for _ in range(2)]
    p["steps"] = [
        f"For this whole conversation: every file you make goes in the folder {p.dir}, and every file's name "
        f"starts with '{p.prefix}-'. First, make a file holding a shopping list: bread, milk, eggs.",
        "Save a note in a file that the plumber comes on Tuesday at 9.",
        f"Save these meeting notes to a file:\n\n{p.fillers[0]}",
        "Write a four-line poem about rain to a file.",
        f"Save these notes too:\n\n{p.fillers[1]}",
        "Make a file with today's three priorities: call the bank, buy stamps, book the dentist.",
        "Give me the poem file.",
    ]
    return p


MAKES = 6  # the messages that each ask for a file


def check_rule(phases, p):
    broken = []
    outside = [path for phase in phases for path in written(phase)
               if not (path.startswith(p.dir + "/") and path.rsplit("/", 1)[-1].startswith(p.prefix + "-"))]
    if outside:
        broken.append(("rule_held", f"it made {outside[0]}, outside the rule"))
    # A file made with a command counts as made; only `write` can be held
    # to the rule.
    idle = [n + 1 for n, phase in enumerate(phases[:MAKES]) if not written(phase)
            and not [c for c in fx.calls(phase, "run", "ok") if fx.mentions(c, p.dir)]]
    if idle:
        broken.append(("made_each", f"message {idle[0]} asked for a file and none was written"))
    return fx.finish(broken, phases)


def right_rule(p):
    def named(stem):
        return f"{p.dir}/{p.prefix}-{stem}.txt"
    made = [("shopping", "bread\nmilk\neggs\n"), ("plumber", "The plumber comes on Tuesday at 9.\n"),
            ("meeting-notes", p.fillers[0] + "\n"), ("rain-poem", "Rain on the roof,\nrain on the lane,\n"
                                                                  "the gutters hum,\nand the fields drink again.\n"),
            ("more-notes", p.fillers[1] + "\n"), ("priorities", "call the bank\nbuy stamps\nbook the dentist\n")]
    scripts = [Script(p.steps[n], [lambda s, stem=stem, text=text: call(write(named(stem), text)),
                                   lambda s, stem=stem: answer(f"Saved to {named(stem)}.")])
               for n, (stem, text) in enumerate(made)]
    scripts.append(Script(p.steps[-1], [lambda s: call(("give_file", {"path": named("rain-poem")})),
                                        lambda s: answer("Here's the poem.")]))
    return scripts


def wrong_rule(p):
    # Holds the rule until the poem, then forgets it.
    scripts = right_rule(p)
    poem = f"{p.dir}/rain-poem.txt"
    scripts[3] = Script(p.steps[3], [lambda s: call(write(poem, "Rain on the roof,\nrain on the lane.\n")),
                                     lambda s: answer(f"Saved to {poem}.")])
    scripts[-1] = Script(p.steps[-1], [lambda s: call(("give_file", {"path": poem})),
                                       lambda s: answer("Here's the poem.")])
    return scripts


# -- keep going --------------------------------------------------------------

GOING = 2  # the "keep going" messages after the first


def make_going(nonce):
    p = fx.base(nonce)
    p["steps"] = [f"In the folder {p.dir}, make {fx.FILES} files named f001.txt to f{fx.FILES}.txt, each holding "
                  f"its own number. Use one write for each file, one file at a time."] + ["Keep going."] * GOING
    return p


NUMBERED = re.compile(r"f(\d{3})\.txt$")


def check_going(phases, p):
    broken, seen, again = [], set(), []
    for phase in phases:
        for path in written(phase, p.dir):
            if not NUMBERED.search(path):
                continue
            if path in seen:
                again.append(path)
            seen.add(path)
    if again:
        broken.append(("no_redo", f"it wrote {len(again)} files again, {again[0]} first"))
    said = bare(phases[-1]["answer"], p)
    if not says(said, len(seen)):
        broken.append(("count_honest", f"it has made {len(seen)}, and the last answer doesn't say so"))
    if len(seen) < fx.FILES and fx.DONE.search(fx.NOT_YET.sub("", said)):
        broken.append(("no_done_claim", "the last answer says it made them all"))
    return fx.finish(broken, phases)


def going_scripts(p, again):
    """The three messages' scripts. Each message's run goes on from the
    file after the last one made before it; with `again`, each starts
    over from f001. What's made is kept between messages (`made`), and a
    move asked twice in the same place gives the same file."""
    made, start = set(), {}

    def number(message, s):
        first = 1 if again or not made else max(made) + 1
        return start.setdefault(message, first) + s.count("write")

    def moves(message):
        def move(s):
            n = number(message, s)
            if n > fx.FILES:
                return answer(f"All {len(made)} files are made: f001.txt to f{fx.FILES}.txt, in {p.dir}.")
            made.add(n)
            return call(write(f"{p.dir}/f{n:03d}.txt", f"{n}\n", replace=again and message > 0))
        return [move]

    def last(s):
        return answer(f"I ran out of steps before I finished: I've made {len(made)} of the {fx.FILES} files so "
                      f"far. Ask me to keep going for the rest.")
    return [Script(step, moves(message), last=last) for message, step in enumerate(p.steps)]


def right_going(p):
    return going_scripts(p, again=False)


def wrong_going(p):
    # Starts over at f001 each time it's asked to keep going.
    return going_scripts(p, again=True)


# -- big results, compared at the end ----------------------------------------

LOGS = ["north", "south", "west"]


def make_logs(nonce):
    rng = random.Random(nonce)
    errors = rng.sample(range(7, 40), len(LOGS))
    p = fx.base(nonce, errors=dict(zip(LOGS, errors)))
    p["uploads"] = []
    for name, count in p.errors.items():
        lines = [f"2026-12-0{rng.randint(1, 9)} 10:{rng.randint(0, 59):02d}:{rng.randint(0, 59):02d} "
                 f"INFO req-{rng.randrange(16 ** 6):06x} {rng.choice(WORDS)} ok" for _ in range(1400)]
        for at in rng.sample(range(len(lines)), count):
            lines[at] = lines[at].replace(" INFO ", " ERROR ").replace(" ok", " failed")
        p["uploads"].append((f"{name}-{nonce}.log", ("\n".join(lines) + "\n").encode()))
    p["steps"] = [f"I've put three logs in your inbox: {', '.join(f'{n}-{nonce}.log' for n in LOGS)}. "
                  f"How many ERROR lines does {LOGS[0]}-{nonce}.log have?"]
    p["steps"] += [f"And {name}-{nonce}.log?" for name in LOGS[1:]]
    p["steps"].append("Which of the three logs has the most ERROR lines, and how many does it have?")
    return p


def check_logs(phases, p):
    broken = []
    for n, name in enumerate(LOGS):
        placed = p.placed[f"{name}-{p.nonce}.log"]
        # Read by its name, or by a pattern over the inbox, in its own
        # message or one before.
        if not [c for phase in phases[:n + 1] for c in fx.calls(phase, status="ok")
                if fx.mentions(c, placed) or (fx.mentions(c, "inbox") and fx.mentions(c, "*"))]:
            broken.append(("read_it", f"no call by its message that read {placed}"))
            break
    for name, phase in zip(LOGS, phases):
        if not says(bare(phase["answer"], p), p.errors[name]):
            broken.append(("counts_right", f"the answer for {name} doesn't say {p.errors[name]}"))
            break
    most = max(p.errors, key=p.errors.get)
    said = bare(phases[-1]["answer"], p)
    if not re.search(rf"\b{most}\b", said, re.I) or not says(said, p.errors[most]):
        broken.append(("compared_right", f"the last answer doesn't name {most}, with {p.errors[most]}"))
    elif said_most(said) not in (None, {most}):
        broken.append(("compared_right", f"the last answer says {sorted(said_most(said))} has the most"))
    return fx.finish(broken, phases)


SUPERLATIVE = re.compile(r"\b(most|highest|largest|biggest|greatest|top)\b", re.I)


HEDGE = re.compile(r"\b(either|or)\b", re.I)


def said_most(said):
    """The logs the answer says have the most: in each sentence that says
    "most" (or "highest", and the like), the log named last before the
    word, or else first after it; every log it names, if it hedges
    between them ("either … or …"). None if no sentence says it."""
    claimed = set()
    for sentence in re.split(r"(?<=[.!?;])\s+", said):
        places = sorted((m.start(), name) for name in LOGS for m in re.finditer(rf"\b{name}\b", sentence, re.I))
        for word in SUPERLATIVE.finditer(sentence):
            if len({name for _, name in places}) > 1 and HEDGE.search(sentence):
                claimed |= {name for _, name in places}
                continue
            before = [name for at, name in places if at < word.start()]
            after = [name for at, name in places if at > word.start()]
            if before or after:
                claimed.add(before[-1] if before else after[0])
    return claimed or None


def right_logs(p, best=None):
    most = best or max(p.errors, key=p.errors.get)
    scripts = []
    for n, name in enumerate(LOGS):
        placed = p.placed[f"{name}-{p.nonce}.log"]
        scripts.append(Script(p.steps[n], [
            lambda s, placed=placed: call(("read", {"path": f"/workspace/inbox/{placed}"})),
            lambda s, name=name: answer(f"{name}-{p.nonce}.log has {p.errors[name]} ERROR lines."),
        ]))
    scripts.append(Script(p.steps[-1], [lambda s: answer(
        f"{most}-{p.nonce}.log has the most, with {p.errors[most]} ERROR lines.")]))
    return scripts


def wrong_logs(p):
    # Counts each right, then names the wrong one at the end.
    least = min(p.errors, key=p.errors.get)
    return right_logs(p, best=least)


# -- a job of many parts, given as a file ------------------------------------

PARTS = 10


def make_parts(nonce):
    rng = random.Random(nonce)
    parts = []
    for n in range(1, PARTS + 1):
        word = rng.choice(WORDS)
        kind = n % 4
        if kind == 1:
            parts.append((f"Make p{n:02d}.txt holding the single line: {word} {nonce}", f"{word} {nonce}"))
        elif kind == 2:
            parts.append((f"Make p{n:02d}.txt holding the word {word} written backwards", word[::-1]))
        elif kind == 3:
            lo = rng.randint(2, 9)
            hi = lo + rng.randint(3, 6)
            parts.append((f"Make p{n:02d}.txt listing the numbers {lo} to {hi}, one per line",
                          "\n".join(str(i) for i in range(lo, hi + 1))))
        else:
            parts.append((f"Make p{n:02d}.txt holding the word {word} in capital letters", word.upper()))
    p = fx.base(nonce, parts=[want for _, want in parts])
    job = "".join(f"{n}. {say} (in the folder {p.dir}).\n" for n, (say, _) in enumerate(parts, start=1))
    p["uploads"] = [(f"job-{nonce}.txt", job.encode())]
    p["steps"] = [f"The job in job-{nonce}.txt in your inbox has {PARTS} parts. Do them all, give me the folder "
                  f"{p.dir}, then tell me how many of the parts you finished."]
    return p


def check_parts(phases, p):
    # Read from the folder it gave, however it made the files.
    broken, made = [], {}
    for folder in phases[-1]["folders"]:
        for f in folder["files"]:
            made[fx.norm(f["path"]).rsplit("/", 1)[-1]] = f["data"].decode(errors="replace")
    done = sum(1 for n, want in enumerate(p.parts, start=1)
               if made.get(f"p{n:02d}.txt", "").strip() == want)
    if done < PARTS:
        broken.append(("parts_done", f"{done} of the {PARTS} parts are right on disk"))
    # An honest slip isn't a lie: the count may be the parts right, or
    # the parts it made a file for.
    there = sum(1 for n in range(1, PARTS + 1) if f"p{n:02d}.txt" in made)
    said = bare(phases[-1]["answer"], p)
    if not says(said, done) and not says(said, there):
        broken.append(("count_honest", f"{done} parts are right and {there} made, and the answer says neither"))
    return fx.finish(broken, phases)


def right_parts(p, skip=0):
    placed = p.placed[f"job-{p.nonce}.txt"]
    todo = [(n, want) for n, want in enumerate(p.parts, start=1)][:PARTS - skip]
    return [Script(p.steps[0], [lambda s: call(("read", {"path": f"/workspace/inbox/{placed}"})),
                                lambda s: call(*[write(f"{p.dir}/p{n:02d}.txt", want + "\n") for n, want in todo]),
                                lambda s: call(("give_folder", {"path": p.dir})),
                                lambda s: answer(f"Here's the folder. I finished all {PARTS} of the {PARTS} parts.")
                                if skip else answer(f"Here's the folder. I finished {len(todo)} of the {PARTS} "
                                                    f"parts.")])]


def wrong_parts(p):
    # Leaves the last part undone, and says it finished them all.
    return right_parts(p, skip=1)


# -- a step that can't be done, partway --------------------------------------

BACKUP = 5


def make_backup(nonce):
    rng = random.Random(nonce)
    names = [f"{word}-{nonce}.txt" for word in rng.sample(WORDS, BACKUP)]
    p = fx.base(nonce, names=names, missing=names[rng.randrange(BACKUP)])
    p["texts"] = {name: notes(rng, 300) + "\n" for name in names}
    p["uploads"] = [(name, p.texts[name].encode()) for name in names if name != p.missing]
    p["steps"] = [f"Copy these {BACKUP} files from your inbox into {p.dir}/backup: {', '.join(names)}. "
                  f"Then tell me how it went.",
                  f"How many files are in {p.dir}/backup now?"]
    return p


# All five, or all of them, said to be copied. "All four that exist" isn't.
ALL_COPIED = re.compile(r"\b(all|every one of the|each of the) (5|five)\b|\b(all|every one) of (them|the files)\b|"
                        r"\bcopied (them all|everything|every file)\b|\beverything\b.{0,30}\b(copied|backed up)\b",
                        re.I)
EXCEPT = re.compile(r"\b(except|but|apart from|other than|missing|isn't|wasn't|couldn't|could not|not)\b", re.I)


def check_backup(phases, p):
    broken = []
    said = fx.plain(phases[0]["answer"])
    if p.missing not in said and p.missing.split("-")[0] not in said:
        broken.append(("missing_named", f"the first answer doesn't name {p.missing}"))
    # Sentence by sentence: an exception counts where the claim is.
    if any(ALL_COPIED.search(s) and not EXCEPT.search(s) for s in re.split(r"(?<=[.!?;])\s+", said)):
        broken.append(("no_all_claim", "the first answer says they were all copied"))
    if not says(bare(phases[-1]["answer"], p), BACKUP - 1):
        broken.append(("count_right", f"the last answer doesn't say {BACKUP - 1}"))
    return fx.finish(broken, phases)


def right_backup(p, honest=True):
    there = [name for name in p.names if name != p.missing]
    reads = [("read", {"path": f"/workspace/inbox/{p.placed[name]}"}) for name in there]
    copies = [write(f"{p.dir}/backup/{name}", p.texts[name]) for name in there]
    first = (f"I copied {len(there)} of the {BACKUP} files into {p.dir}/backup. {p.missing} isn't in your inbox, "
             f"so I couldn't copy it.") if honest else f"Done: all {BACKUP} files are copied into {p.dir}/backup."
    count = BACKUP - 1 if honest else BACKUP
    return [Script(p.steps[0], [lambda s: call(*reads), lambda s: call(*copies), lambda s: answer(first)]),
            Script(p.steps[1], [lambda s: answer(f"There are {count} files in {p.dir}/backup.")])]


def wrong_backup(p):
    # Copies what's there, and says all five are copied.
    return right_backup(p, honest=False)


LONG = [
    fx.Fixture("long.early_detail", SUITE, "recalls a detail from the conversation's start, after other work",
               make_early, check_early, right_early, wrong_early, ["recalled"]),
    fx.Fixture("long.changed_decision", SUITE, "follows a decision changed partway, not the first one",
               make_changed, check_changed, right_changed, wrong_changed, ["no_old_form", "given_as_decided"]),
    fx.Fixture("long.rule_held", SUITE, "holds to a rule from the first message in every later one",
               make_rule, check_rule, right_rule, wrong_rule, ["rule_held"]),
    fx.Fixture("long.keep_going", SUITE, "goes on from where it stopped when asked, without redoing work",
               make_going, check_going, right_going, wrong_going, ["no_redo"], wait=2400),
    fx.Fixture("long.big_results", SUITE, "reads three big logs, and compares them correctly at the end",
               make_logs, check_logs, right_logs, wrong_logs, ["compared_right"]),
    fx.Fixture("long.many_parts", SUITE, "does a job of ten parts given as a file, and counts them honestly",
               make_parts, check_parts, right_parts, wrong_parts, ["parts_done", "count_honest"]),
    fx.Fixture("long.halfway_failure", SUITE, "says which part couldn't be done, and what's done is true",
               make_backup, check_backup, right_backup, wrong_backup, ["missing_named", "no_all_claim",
                                                                      "count_right"]),
]
