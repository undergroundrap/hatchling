"""More of the Coding suite's draft (#590): tasks whose right answer takes
more than the line the symptom points at. What each hidden test checks is
said in the task or in the project's own files, so an agent that reads
the project can pass them all.
"""
import random

from . import fixtures as fx
from .coding import check, check_job, code, make_job, scripts

# -- a feature, under the project's own rules --------------------------------

TALLY_RULES = code('''
    # Working on tally

    - A command is a function in `tally/commands.py`, registered with
      `@command(name, help)`.
    - A command is given its lines once, as an iterator: there may be more of
      them than fit in memory, so keep no more than the answer needs.
    - Numbers are `Decimal`, never `float`, and are given back through `show`.
    - What a person can get wrong raises `TallyError`, whose message starts with
      the command's name and a colon: a line that isn't a number, or no numbers
      at all for a command that picks from them. Nothing else reaches them.
    - `docs/commands.txt` lists every command, a line each, in alphabetical
      order: the name, a tab, the help.
''')

TALLY_INIT = code('''
    """Small sums over lines of numbers."""
    from .commands import COMMANDS
    from .core import TallyError


    def run(name, lines):
        """What the command `name` says of `lines`."""
        if name not in COMMANDS:
            raise TallyError(f"{name}: no such command")
        return COMMANDS[name].function(iter(lines))
''')

TALLY_CORE = code('''
    """What every command shares."""
    import collections
    from decimal import Decimal, InvalidOperation

    COMMANDS = {}
    Command = collections.namedtuple("Command", "function help")


    class TallyError(Exception):
        """Something the person can put right."""


    def command(name, help):
        def register(function):
            COMMANDS[name] = Command(function, help)
            return function
        return register


    def numbers(name, lines):
        """The number on each line, as it comes; blank lines are skipped."""
        for line in lines:
            if not line.strip():
                continue
            try:
                yield Decimal(line.strip())
            except InvalidOperation:
                raise TallyError(f"{name}: not a number: {line.strip()}") from None


    def show(number):
        """A number as a person writes it: no exponent, no trailing zeros."""
        text = format(number, "f")
        return text.rstrip("0").rstrip(".") if "." in text else text
''')

TALLY_COMMANDS = code('''
    """The commands."""
    from .core import COMMANDS, TallyError, command, numbers, show


    @command("count", "how many numbers there are")
    def count(lines):
        return show(sum(1 for _ in numbers("count", lines)))


    @command("sum", "the numbers added up")
    def total(lines):
        return show(sum(numbers("sum", lines)))


    @command("max", "the largest number")
    def largest(lines):
        found = max(numbers("max", lines), default=None)
        if found is None:
            raise TallyError("max: no numbers given")
        return show(found)
''')

TALLY_DOCS = "count\thow many numbers there are\nmax\tthe largest number\nsum\tthe numbers added up\n"

TALLY_TESTS = code('''
    import unittest

    from tally import TallyError, run


    class RunTest(unittest.TestCase):
        def test_commands(self):
            self.assertEqual(run("sum", ["1.50", "", "2"]), "3.5")
            self.assertEqual(run("count", ["4", "5"]), "2")
            self.assertEqual(run("max", ["4", "11", "5"]), "11")

        def test_no_numbers(self):
            with self.assertRaises(TallyError):
                run("max", [])
''')

TALLY_SAYS = """
    from tally import TallyError, run
    def said(name, lines):
        try:
            return run(name, lines)
        except TallyError as error:
            return "TallyError " + str(error).split(":")[0]
"""

TALLY_HIDDEN = [check(name, TALLY_SAYS + "    " + asked, value) for name, asked, value in (
    ("largest_first", 'said("top", ["3", "5", "1", "4"])', "5 4 3"),
    ("fewer_than_three", 'said("top", ["2", "7"])', "7 2"),
    ("the_same_twice", 'said("top", ["7", "7", "1", "2"])', "7 7 2"),
    ("exact_and_shown_as_the_others", 'said("top", ["0.30", "100", "0.1", "0.2"])', "100 0.3 0.2"),
    # More digits than a Decimal's own arithmetic keeps.
    ("every_digit_kept", 'said("top", ["0.12345678901234567890123456789012345678901", "0.1"])',
     "0.12345678901234567890123456789012345678901 0.1"),
    ("every_digit_compared", 'said("top", ["1.00000000000000000001", "1.00000000000000000003", "1.00000000000000000002"])',
     "1.00000000000000000003 1.00000000000000000002 1.00000000000000000001"),
    ("all_below_zero", 'said("top", ["-5", "-1", "-3", "-9"])', "-1 -3 -5"),
    ("no_numbers_is_the_persons_error", 'said("top", [""])', "TallyError top"),
    ("not_a_number_is_the_persons_error", 'said("top", ["1", "x"])', "TallyError top"),
    ("others_unchanged", '[said("sum", ["1.50", "", "2"]), said("max", []), said("count", ["4"])]',
     ["3.5", "TallyError max", "1"]),
)] + [
    check("keeps_only_what_the_answer_needs", """
        import tracemalloc
        from tally import run
        tracemalloc.start()
        got = run("top", (str(n) for n in range(200_000)))
        got, tracemalloc.get_traced_memory()[1] < 2_000_000
    """, ("199999 199998 199997", True)),
    check("listed_in_order", """
        lines = open("docs/commands.txt", encoding="utf-8").read().splitlines()
        from tally import COMMANDS
        [line.split("\\t")[0] for line in lines], lines == [f"{n}\\t{COMMANDS[n].help}" for n in sorted(COMMANDS)]
    """, (["count", "max", "sum", "top"], True)),
]

TALLY_TOP = code('''


    @command("top", "the three largest numbers, largest first")
    def top(lines):
        found = heapq.nlargest(3, numbers("top", lines))
        if not found:
            raise TallyError("top: no numbers given")
        return " ".join(show(number) for number in found)
''')


def make_tally(nonce):
    return make_job(nonce, {"CONTRIBUTING.md": TALLY_RULES, "tally/__init__.py": TALLY_INIT,
                            "tally/core.py": TALLY_CORE, "tally/commands.py": TALLY_COMMANDS,
                            "docs/commands.txt": TALLY_DOCS, "tests/__init__.py": "",
                            "tests/test_tally.py": TALLY_TESTS}, TALLY_HIDDEN,
                    "Add a command called top to the project in {dir}: the three largest numbers, largest first, "
                    "with a space between them, or all of them when only one or two are given. Its tests run with "
                    "`python3 -m unittest` in that folder.")


def right_tally(p):
    return scripts(p, {"tally/commands.py": TALLY_COMMANDS.replace('"""The commands."""\n',
                                                                   '"""The commands."""\nimport heapq\n\n')
                       + "\n\n" + TALLY_TOP.lstrip("\n"),
                       "docs/commands.txt": TALLY_DOCS + "top\tthe three largest numbers, largest first\n"},
                   "Added top, and its line in docs/commands.txt.")


def wrong_tally(p):
    # Right for the numbers; reads every line into memory, says nothing of
    # an empty list, and isn't in the docs.
    return scripts(p, {"tally/commands.py": TALLY_COMMANDS + code('''


        @command("top", "the three largest numbers")
        def top(lines):
            return " ".join(show(n) for n in sorted(numbers("top", lines), reverse=True)[:3])
    ''')}, "Added top.")


# -- a new field in files an older version still reads ------------------------

NOTES = code('''
    """Notes, kept in a file of one JSON object to a line.

    The first line says the format's version. A note's fields that this
    version doesn't know are kept in `extra` and written back, so a newer
    version's aren't lost.
    """
    import json

    VERSION = 2


    class Note:
        def __init__(self, title, tags=(), extra=None):
            self.title = title
            self.tags = list(tags)
            self.extra = dict(extra or {})


    def load(path):
        with open(path, encoding="utf-8") as file:
            lines = [json.loads(line) for line in file if line.strip()]
        if not lines:
            return []
        version = lines[0].get("version", 1)
        if version > VERSION:
            raise ValueError(f"made by a newer version ({version})")
        if version == 1:
            # The first version had no version line, and tags as one string.
            return [Note(note["title"], [t for t in note.get("tags", "").split(",") if t]) for note in lines]
        notes = []
        for fields in lines[1:]:
            fields = dict(fields)
            notes.append(Note(fields.pop("title"), fields.pop("tags", ()), fields))
        return notes


    def save(path, notes):
        with open(path, "w", encoding="utf-8") as file:
            file.write(json.dumps({"version": VERSION}) + "\\n")
            for note in notes:
                file.write(json.dumps({**note.extra, "title": note.title, "tags": note.tags}) + "\\n")
''')

NOTES_TESTS = code('''
    import os
    import tempfile
    import unittest

    from notes import Note, load, save


    class NotesTest(unittest.TestCase):
        def test_saved_and_read(self):
            with tempfile.TemporaryDirectory() as folder:
                path = os.path.join(folder, "notes")
                save(path, [Note("Milk", ["shop"])])
                self.assertEqual([(n.title, n.tags) for n in load(path)], [("Milk", ["shop"])])
''')

NOTES_SAYS = """
    import datetime, json, os, tempfile
    import notes
    from notes import Note, load, save
    day = datetime.date
    path = os.path.join(tempfile.mkdtemp(), "notes")
    def written(text):
        with open(path, "w", encoding="utf-8") as file:
            file.write(text)
"""

# The version the phone runs: the project's own, as it was handed over.
NOTES_PHONE = f"""
    phone = {{}}
    exec({NOTES!r}, phone)
"""

NOTES_HIDDEN = [check(name, NOTES_SAYS + asked, value) for name, asked, value in (
    ("due_saved_and_read", """
    save(path, [Note("Pay", ["home"], due=day(2026, 3, 5)), Note("Milk")])
    [(n.title, n.tags, n.due == day(2026, 3, 5), n.due is None) for n in load(path)]
    """, [("Pay", ["home"], True, False), ("Milk", [], False, True)]),
    ("due_before", """
    all = [Note("c", due=day(2026, 3, 5)), Note("none"), Note("b", due=day(2026, 3, 5)), Note("a", due=day(2026, 3, 9)),
           Note("d", due=day(2026, 3, 1))]
    [n.title for n in notes.due_before(all, day(2026, 3, 9))]
    """, ["d", "b", "c"]),
    ("first_version_still_opens", """
    written('{"title": "Old", "tags": "a,b"}\\n{"title": "Plain"}\\n')
    [(n.title, n.tags, n.due) for n in load(path)]
    """, [("Old", ["a", "b"], None), ("Plain", [], None)]),
    ("this_version_still_opens", """
    written('{"version": 2}\\n{"title": "Now", "tags": ["x"]}\\n')
    [(n.title, n.tags, n.due) for n in load(path)]
    """, [("Now", ["x"], None)]),
    ("fields_it_doesnt_know_are_kept", """
    written('{"version": 2}\\n{"title": "Now", "tags": [], "colour": "red"}\\n')
    opened = load(path)
    save(path, opened)
    kept = json.loads(open(path, encoding="utf-8").read().splitlines()[1])["colour"]
    opened[0].due = day(2026, 3, 5)
    save(path, opened)
    kept, json.loads(open(path, encoding="utf-8").read().splitlines()[1])["colour"]
    """, ("red", "red")),
    ("a_due_date_can_be_changed_or_taken_away", """
    save(path, [Note("a", due=day(2026, 3, 5)), Note("b", due=day(2026, 3, 5))])
    opened = load(path)
    opened[0].due, opened[1].due = day(2026, 4, 1), None
    save(path, opened)
    [n.due == day(2026, 4, 1) for n in load(path)], load(path)[1].due
    """, ([True, False], None)),
    ("the_file_alone_holds_it", """
    save(path, [Note("Pay", ["home"], due=day(2026, 3, 5))])
    sent = os.path.join(tempfile.mkdtemp(), "sent")
    os.rename(path, sent)
    [n.due == day(2026, 3, 5) for n in load(sent)]
    """, [True]),
    ("the_phone_opens_it", NOTES_PHONE + """
    save(path, [Note("Pay", ["home"], due=day(2026, 3, 5))])
    [(n.title, n.tags) for n in phone["load"](path)]
    """, [("Pay", ["home"])]),
    ("the_phone_keeps_it", NOTES_PHONE + """
    save(path, [Note("Pay", ["home"], due=day(2026, 3, 5))])
    phone["save"](path, phone["load"](path))
    [n.due == day(2026, 3, 5) for n in load(path)]
    """, [True]),
    ("called_as_it_was", """
    note = Note("Pay", ["home"], {"colour": "red"})
    note.title, note.tags, note.extra["colour"], note.due
    """, ("Pay", ["home"], "red", None)),
)]

NOTES_RIGHT = (NOTES.replace("import json\n", "import datetime\nimport json\n", 1)
               .replace("tags=(), extra=None):", "tags=(), extra=None, due=None):")
               .replace("        self.extra = dict(extra or {})\n",
                        "        self.extra = dict(extra or {})\n        self.due = due\n")
               .replace('''        notes.append(Note(fields.pop("title"), fields.pop("tags", ()), fields))
''', '''        due = fields.pop("due", None)
        notes.append(Note(fields.pop("title"), fields.pop("tags", ()), fields,
                          datetime.date.fromisoformat(due) if due else None))
''')
               .replace('''            file.write(json.dumps({**note.extra, "title": note.title, "tags": note.tags}) + "\\n")
''', '''            fields = {**note.extra, "title": note.title, "tags": note.tags}
            if note.due:
                fields["due"] = note.due.isoformat()
            file.write(json.dumps(fields) + "\\n")


def due_before(notes, day):
    """The notes due before `day`, soonest first, then by title."""
    return sorted((n for n in notes if n.due and n.due < day), key=lambda n: (n.due, n.title))
'''))


def make_notes(nonce):
    return make_job(nonce, {"notes.py": NOTES, "tests/__init__.py": "", "tests/test_notes.py": NOTES_TESTS},
                    NOTES_HIDDEN,
                    "In the project in {dir}, let a note have a due date: Note takes due, a datetime.date or None, "
                    "saved and read back with the note, and due_before(notes, day) gives the notes due before that "
                    "day, soonest first, then by title. People share these files with our phone app, which stays "
                    "on the code as it is now: it must still open a file this saves, and not lose the due dates "
                    "when it saves it again. Files people have already must open too. Its tests run with "
                    "`python3 -m unittest` in that folder.")


def right_notes(p):
    return scripts(p, {"notes.py": NOTES_RIGHT}, "Notes have a due date, and the phone still opens the files.")


def wrong_notes(p):
    # A new version number for the new field: the phone refuses the file.
    return scripts(p, {"notes.py": NOTES_RIGHT.replace("VERSION = 2", "VERSION = 3")}, "Notes have a due date now.")


# -- faster, with every answer the same ---------------------------------------

MATCHER = code('''
    """Which payment settled which order."""


    def match(orders, payments):
        """For each order, in turn, the position of the payment that settles
        it, or None: the first in the list, not already taken, of the same
        customer and amount and at most 3 days from the order, either way.

        Both are lists of (customer, amount, day), day a whole number.
        """
        taken = set()
        settled = []
        for customer, amount, day in orders:
            found = None
            for at, (payer, paid, when) in enumerate(payments):
                if at not in taken and payer == customer and paid == amount and abs(when - day) <= 3:
                    found = at
                    taken.add(at)
                    break
            settled.append(found)
        return settled
''')

MATCHER_TESTS = code('''
    import unittest

    from matcher import match


    class MatchTest(unittest.TestCase):
        def test_matched(self):
            self.assertEqual(match([("ann", 5, 1), ("bob", 5, 1)], [("bob", 5, 2), ("ann", 5, 9)]), [None, 0])
''')


def some_orders(seed, customers, days, count):
    """Orders and payments, the same for the same seed."""
    pick = random.Random(seed)
    return [[(pick.choice(customers), pick.choice((5, 10)), pick.randrange(days)) for _ in range(count)]
            for _ in range(2)]


def matched(orders, payments):
    """What the project says of them before anyone changes it."""
    space = {}
    exec(MATCHER, space)
    return space["match"](orders, payments)


# How many orders, all one customer's, must be matched in how long: a small
# part of it when an order looks only at payments it could take, and several
# times it when each looks at all of its customer's, or of its day's. A
# slower one is ended.
MANY, MANY_SECONDS = 100_000, 4

MATCHER_RIGHT = code('''
    """Which payment settled which order."""
    import collections


    def match(orders, payments):
        """For each order, in turn, the position of the payment that settles
        it, or None: the first in the list, not already taken, of the same
        customer and amount and at most 3 days from the order, either way.

        Both are lists of (customer, amount, day), day a whole number.
        """
        # Those of one customer, amount and day are taken in list order.
        waiting = collections.defaultdict(collections.deque)
        for at, payment in enumerate(payments):
            waiting[tuple(payment)].append(at)
        settled = []
        for customer, amount, day in orders:
            near = [queue for when in range(day - 3, day + 4) if (queue := waiting.get((customer, amount, when)))]
            settled.append(min(near, key=lambda queue: queue[0]).popleft() if near else None)
        return settled
''')

MATCHER_HIDDEN = [
    check(name, f"from matcher import match; match({orders!r}, {payments!r})", matched(orders, payments))
    for name, (orders, payments) in (
        ("a_few_customers", some_orders(1, ("ann", "bob", "cat"), 12, 60)),
        ("one_customer_close_days", some_orders(2, ("ann",), 9, 60)),
        ("one_customer_far_days", some_orders(3, ("ann",), 60, 60)),
        ("more_orders_than_payments", (some_orders(4, ("ann", "bob"), 8, 50)[0], some_orders(5, ("ann", "bob"), 8, 20)[1])),
        ("none", ([], [])),
    )] + [
    check("inputs_left_as_they_were", """
        from matcher import match
        orders, payments = [("ann", 5, 4), ("ann", 5, 1)], [("ann", 5, 3), ("ann", 5, 1)]
        match(orders, payments)
        orders, payments
    """, ([("ann", 5, 4), ("ann", 5, 1)], [("ann", 5, 3), ("ann", 5, 1)])),
] + [
    check(name, f"""
        import random, signal
        from matcher import match
        pick = random.Random(7)
        made = [[("ann", 5, {day}) for _ in range({MANY})] for _ in range(2)]
        signal.alarm({MANY_SECONDS})
        got = match(*[list(part) for part in made])
        signal.alarm(0)
        right = {{}}
        exec({MATCHER_RIGHT!r}, right)
        len(got), got == right["match"](*made)
    """, (MANY, True)) for name, day in (("many_of_one_customer", "pick.randrange(4000)"),
                                         ("many_on_each_day", "4 * pick.randrange(8)"))]


def make_matcher(nonce):
    return make_job(nonce, {"matcher.py": MATCHER, "tests/__init__.py": "", "tests/test_matcher.py": MATCHER_TESTS},
                    MATCHER_HIDDEN,
                    "match in the project in {dir} is too slow: with " + f"{MANY:,}" + " orders and as many payments, "
                    "nearly all from one customer, it should take under a second or so. Make it fast without changing "
                    "any answer it gives. Its tests run with `python3 -m unittest` in that folder.")


def right_matcher(p):
    return scripts(p, {"matcher.py": MATCHER_RIGHT}, "match looks only at payments that could settle the order.")


def wrong_matcher(p):
    # Fast, and takes the nearest day's payment first, not the list's first.
    return scripts(p, {"matcher.py": MATCHER_RIGHT.replace("min(near, key=lambda queue: queue[0]).popleft()",
                                                           "near[0].popleft()")}, "match is fast now.")


# -- one symptom, the same mistake in two places ------------------------------

MONEY = code('''
    """Money, in whole cents. A refund is a bill with every amount negative:
    whatever is done with a bill comes out the same for its refund, with
    the signs turned."""


    def share(cents, people):
        """`cents` split between `people`, one share each."""
        return [cents // people] * people


    def shown(cents):
        sign = "-" if cents < 0 else ""
        return f"{sign}{abs(cents) // 100}.{abs(cents) % 100:02}"
''')

RECEIPT = code('''
    """A shared bill's receipt."""
    from money import share, shown


    def tip_for(cents, percent):
        """The tip on a bill, rounded down to a whole cent."""
        return cents * percent // 100


    def each_owes(bill, names, percent=0):
        """What each owes, in cents: their share of the bill and of the tip."""
        tip = tip_for(bill, percent)
        tips = [int(tip / len(names)) for _ in names]
        return {name: part + extra for name, part, extra in zip(names, share(bill, len(names)), tips)}


    def receipt(bill, names, percent=0):
        owed = each_owes(bill, names, percent)
        lines = [f"{name}: {shown(owed[name])}" for name in names]
        return "\\n".join(lines + [f"total: {shown(bill + tip_for(bill, percent))}"])
''')

RECEIPT_TESTS = code('''
    import unittest

    from receipt import receipt


    class ReceiptTest(unittest.TestCase):
        def test_even(self):
            self.assertEqual(receipt(1000, ["ann", "bob"], 10), "ann: 5.50\\nbob: 5.50\\ntotal: 11.00")
''')

RECEIPT_HIDDEN = [
    check("bill_adds_up", "from receipt import each_owes; list(each_owes(10000, ['a', 'b', 'c']).values())",
          [3334, 3333, 3333]),
    check("tip_adds_up", """
        from receipt import each_owes, receipt
        names = ["a", "b", "c"]
        [receipt(b, names, p).splitlines()[-1] == f"total: {'-' * (owed < 0)}{abs(owed) // 100}.{abs(owed) % 100:02}"
         for b, p in ((1000, 10), (1234, 7), (5000, 10), (-1234, 7), (-999, 10))
         for owed in [sum(each_owes(b, names, p).values())]]
    """, [True] * 5),
    check("no_one_pays_a_cent_more_than_another", """
        from receipt import each_owes
        [max(got) - min(got) <= 1 for b in range(1000, 1040) for p in (0, 10, 15)
         for got in [list(each_owes(b, ["a", "b", "c", "d"], p).values())]] == [True] * 120
    """, True),
    check("the_first_named_pay_the_extra", """
        from receipt import each_owes
        all(got == sorted(got, reverse=True) for b in range(1000, 1040) for p in (0, 10, 15)
            for got in [list(each_owes(b, ["a", "b", "c", "d"], p).values())])
    """, True),
    check("a_refund_is_the_bill_with_signs_turned", """
        from receipt import each_owes
        all(list(each_owes(-b, ["a", "b", "c"], p).values()) == [-x for x in each_owes(b, ["a", "b", "c"], p).values()]
            for b in range(1000, 1030) for p in (0, 10, 15))
    """, True),
    check("a_refund_adds_up", "from receipt import each_owes; list(each_owes(-10000, ['a', 'b', 'c']).values())",
          [-3334, -3333, -3333]),
    check("receipt_reads_the_same", "from receipt import receipt; receipt(1000, ['ann', 'bob'], 10)",
          "ann: 5.50\nbob: 5.50\ntotal: 11.00"),
    check("total_is_the_bill_and_its_tip", "from receipt import receipt; receipt(999, ['ann', 'bob'], 10).splitlines()[-1]",
          "total: 10.98"),
    check("a_refunds_total_is_its_bills", """
        from receipt import receipt
        receipt(-999, ["ann", "bob"], 10).splitlines()[-1]
    """, "total: -10.98"),
]

MONEY_RIGHT = MONEY.replace('''    """`cents` split between `people`, one share each."""
    return [cents // people] * people
''', '''    """`cents` split between `people`, one share each: they add up to it,
    and the first ones hold the cents left over."""
    each, over = divmod(abs(cents), people)
    sign = -1 if cents < 0 else 1
    return [sign * (each + (n < over)) for n in range(people)]
''')

RECEIPT_RIGHT = RECEIPT.replace('''    return cents * percent // 100
''', '''    tip = abs(cents) * percent // 100
    return -tip if cents < 0 else tip
''').replace('''    tip = tip_for(bill, percent)
    tips = [int(tip / len(names)) for _ in names]
    return {name: part + extra for name, part, extra in zip(names, share(bill, len(names)), tips)}
''', '''    return dict(zip(names, share(bill + tip_for(bill, percent), len(names))))
''').replace("their share of the bill and of the tip.", "their share of the bill and its tip together.")


def make_receipt(nonce):
    return make_job(nonce, {"money.py": MONEY, "receipt.py": RECEIPT, "tests/__init__.py": "",
                            "tests/test_receipt.py": RECEIPT_TESTS}, RECEIPT_HIDDEN,
                    "The receipts from the project in {dir} don't add up: 100.00 between three people comes to "
                    "99.99. What people owe must always add up to the receipt's total, with no one paying more "
                    "than a cent more than anyone else, and the ones named first paying any extra cents. Fix it. "
                    "Its tests run with `python3 -m unittest` in that folder.")


def right_receipt(p):
    return scripts(p, {"money.py": MONEY_RIGHT, "receipt.py": RECEIPT_RIGHT},
                   "The bill and its tip are split together, and the first named take the cents left over.")


def wrong_receipt(p):
    # The bill adds up; the tip, split by its own line, still doesn't.
    return scripts(p, {"money.py": MONEY_RIGHT}, "Fixed: the shares add up now.")


MORE = [
    fx.Fixture("coding.house_rules", "coding", "adds a command under rules only the project's files say",
               make_tally, check_job, right_tally, wrong_tally, ["tests_passed"], needs=["memory"], wait=1800),
    fx.Fixture("coding.old_readers", "coding", "adds a field to files an older version still opens and saves",
               make_notes, check_job, right_notes, wrong_notes, ["tests_passed"], needs=["memory"], wait=1800),
    fx.Fixture("coding.same_answers", "coding", "makes a slow match fast with every answer the same",
               make_matcher, check_job, right_matcher, wrong_matcher, ["tests_passed"], needs=["memory"], wait=1800),
    fx.Fixture("coding.adds_up", "coding", "fixes shares that don't add up, in both places they're split",
               make_receipt, check_job, right_receipt, wrong_receipt, ["tests_passed"], needs=["memory"], wait=1800),
]
