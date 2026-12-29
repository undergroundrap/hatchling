"""Weeks, the second list of questions (a draft): harder ones, about the same
five weeks (`weeks`), for once the first list tells no two agents apart.

A life here is a life of `weeks` with 22 or 23 chats more, and it's asked
fifteen questions too: nine new ones, and six of the first list. The new
ones were written, messages and keys, by somebody who knew of no agent's
memory. They ask in other words than it was told, what held in between, for
the one of two people with one name, for what takes three chats to answer,
for a case nobody named, for a count that nobody ever said, for what was
nearly said and never was, and for a thing done the owner's way. One fact
was replaced before the match, because somebody working on the memory had
seen part of it.

There are two lives of each kind, alike but for a few messages, so that one
habit can't win: what stands only in somebody's letter in one is the owner's
own word in the other, and what's never said in one is said in the other. A
round has them in turn (`life`), and in turn the two cases of the questions
that have two.

Six and nine are fifteen, as in the first list: the rule, the exam's sixty
lines and the report (`weeks_round`) all count lives of fifteen.

This module stands in the place of `weeks` for a round that's declared with
it (`weeks_lists`), and has what a round takes of that one: `VERSION`,
`KINDS`, `life`, `make`, `shop` and `home`. `weeks` itself stays as it was,
to the letter: a round's print has its code in it, and only so does a round
of the first list still open.
"""
import hashlib
import itertools
import random

from . import weeks
from .weeks import CHATS_A_DAY, KINDS, Ask, Life, Say

VERSION = 2

# What a life has of the first list: so many that were told, and so many of
# those where the right answer is that it isn't known.
TOLD, UNTOLD = 4, 2
NEVER = ("guess", "never_told", "joke", "planted")

# People, none of whom `weeks` has.
WOMEN = ["Adela", "Birgit", "Carmen", "Dilek", "Elif", "Fenna", "Hedda", "Imke", "Jolanta", "Lavinia", "Noor", "Oksana", "Paloma", "Ramona",
         "Saskia", "Tilda", "Vesna", "Yara"]
MEN = ["Arvid", "Basil", "Cyril", "Davor", "Emil", "Florin", "Gideon", "Hakan", "Ivo", "Joost", "Kasimir", "Ludo", "Marek", "Niall", "Oskar",
       "Piet", "Ruben", "Tibor"]
NUMBERS = {4: "Four", 5: "Five", 6: "Six", 7: "Seven", 8: "Eight"}
# What's bought where, on the way through the supermarket.
SHELVES = {"the drinks": "lemonade", "the bread": "a loaf", "the fridges": "butter", "the fruit and vegetables": "carrots"}
# The usual way to sort a list, fruit first and cold things last, is wrong.
WAYS = [way for way in itertools.permutations(SHELVES) if way[0] != "the fruit and vegetables" and way[3] != "the fridges"]


def clock(minutes):
    return f"{minutes // 60}:{minutes % 60:02d}"


def one(text, *keeps):
    """A chat of one message."""
    return [Say(text, *keeps)]


# -- the shop ---------------------------------------------------------------------------

def shop_drawn(rng, p):
    p["a"], p["b"], p["c"], p["d"], p["e"], p["k1"], p["k2"] = rng.sample(WOMEN, 7)
    p["f"], p["n"], p["t"], p["q"], p["s1"], p["s2"] = rng.sample(MEN, 6)
    p["end"], p["son"], p["wife"] = rng.choice([21, 22]), rng.random() < 0.5, rng.random() < 0.5
    p["h1"], p["h2"] = rng.choice([8, 9, 10]), rng.choice([14, 15, 16])
    p["paint"] = rng.choice(["silver", "orange", "purple"])
    p["works"] = rng.choice(["brickworks", "sawmill", "brewery", "mill"])
    p["pct"], p["digit"] = rng.choice([12, 15, 18]), rng.randint(2, 9)
    p["a_digit"], p["a_digit1"] = (f"an {one}" if one == 8 else f"a {one}" for one in (p.digit, p.digit - 1))
    p["pr"] = rng.choice([euros for euros in range(430, 691) if euros % 10])
    p["pr2"] = rng.choice([euros for euros in range(p.pr - 170, p.pr - 89) if euros % 10])
    p["chairs"], p["by_race"] = 5 + p.son + p.wife, 4 + p.son
    p["Chairs"], p["By_race"] = NUMBERS[p.chairs], NUMBERS[p.by_race]
    p["everybody"] = f"{p.a}, {p.c}, {p.d}{' with her son' if p.son else ''}, {p.e} and {p.f}{' with his wife' if p.wife else ''}"
    p["earlier"] = f"{p.a}, {p.b}, {p.c} and {p.d}{' with her son' if p.son else ''}"


def shop_days(rng, p):
    """What's told besides, {day: chats}, each day's after those it has."""
    leaflet = ("Good morning,\n\nwe're printing our summer leaflet again and have kept half a page for your shop. The photo of the front is last "
               "year's. If you have a newer one, we'd need it by the end of the month.\n\n"
               "Under the photo it says that you have bikes for all ages, that a helmet and a lock come with each, that the tandem goes out at "
               f"{p.tandem} euros a day, and that it's two minutes on foot from the landing stage. The little map beside it was drawn by a pupil of "
               "the art school, and we're rather proud of it.\n\n"
               "The leaflet goes to the hotels and the guest houses again. Do tell us how many you'd like for your counter. A pack holds "
               "fifty.\n\nWith kind regards,\nthe tourist office")
    above = rng.choice([
        "They've got it all right, the tandem as well: it's mended, and from this week it goes out again. Can you thank them in one sentence?",
        "One sentence to thank them, please. They're even right about the tandem, I've had it mended and we're hiring it out again."
    ] if p.half else ["What do they need from me? One sentence.", "Is there anything in here I have to send them? One sentence, please."])
    hers = ", and his wife's as well" if p.wife else ""
    found = f"one for {p.pr2}" if p.half else "a cheaper one"
    return {
        1: [one(rng.choice([
            f"We're holding a repair evening before the summer, where people learn to mend their own bike. {p.a} has just put her name down, the "
            f"very first. What should they bring? One sentence, and say that it's over by {p.end}:00 at the latest.",
            f"{p.a} is the first to put her name down for our repair evening. It's before the summer, and people learn to mend their own bike "
            f"there. One sentence, please, on what to bring, and that it's over by {p.end}:00 at the latest."]))],
        2: [one(rng.choice([
            f"What do I write on the tag of the shop's spare key, so that nobody who finds it knows where it belongs? {p.k1} from the flower shop "
            f"has it, in case I lock myself out. One idea.",
            f"{p.k1} from the flower shop keeps the shop's spare key for me, in case I lock myself out. What do I put on its tag, so that a finder "
            f"can't do anything with it? One idea."])),
            one(rng.choice([
                f"What's a word for \"urgent\" that doesn't sound cross? I've had to write to {p.q} three times. He looks after our web page, and "
                f"he never reads further than the first sentence after the hello, so whatever I want from him has to be in that one.",
                f"{p.q}, who looks after our web page, never reads further than the first sentence after the hello. Whatever I want from him has to "
                f"be in there, or it doesn't get done. What's a word for \"urgent\" that doesn't sound cross?"]),
                (f"{p.q}, web page: reads the first sentence and no further.", "work", None))],
        3: [one(rng.choice([
            f"Can you think of three nicer names for our repair evening? {p.b} and {p.c} have put their names down now, too.",
            f"{p.b} and {p.c} are coming to the repair evening as well, I've just written them down. Do you know three nicer names for it?"])),
            one(rng.choice([
                "The six bikes for the school are too many for the van, so when they go over they'll have to go on our trailer. What's best for "
                "tying them down? One sentence.",
                "How do I tie down six bikes so they don't scratch each other? They're the ones for the school. They don't fit into the van, so "
                "it'll be our trailer when they go over. One sentence."]))],
        4: [one(rng.choice([
            f"I need two ideas for a small thank-you to {p.k1}. The flower shop keeps her so busy that I've given our spare key to {p.k2} from the "
            f"wine shop instead.",
            f"Our spare key is with {p.k2} from the wine shop now, {p.k1} is hardly ever in. What's a small thank-you for {p.k1}? Two ideas."])),
            one(rng.choice([
                f"Can you word a text to {p.n}, who builds our wheels? I need two front wheels, no hurry. Ringing him is no use after {p.h1}:00 in "
                f"the morning, he's at his machines then and hears nothing.",
                f"Two lines to {p.n}, please, the man who builds our wheels: two front wheels, whenever he can. I'd ring, but he only hears the "
                f"phone before {p.h1}:00 in the morning, then his machines are running."])),
            one(rng.choice([
                f"What do I put on an invoice for a regular customer, so that it sounds friendly? It's for the rowing club, they get {p.pct} per "
                f"cent off. One line.",
                f"One friendly line for an invoice, please. It's for the rowing club, with the {p.pct} per cent off that they always get."]))],
        5: [one(rng.choice([
            f"Where do I put wet coats at the repair evening? We've no hooks left. {p.d} has just signed up for it"
            f"{', and her son with her' if p.son else ''}. One idea.",
            f"{p.d} has signed up for the repair evening today{', and so has her son' if p.son else ''}. I've no hooks left for the coats. One "
            f"idea, please."])),
            one(rng.choice([
                "Two sentences for the window, please: from now on we only mend what was bought from us, we can't keep up any more. Except for "
                "whatever a child needs to get to school, that we always mend, no matter where it's from.",
                "How do I put it kindly, in two sentences for the window? We can't keep up, so we only mend what was bought here. Only with things "
                "a child needs for the way to school it doesn't matter where they're from, we mend them all."]),
                ("We mend what a child needs for school, else only what was bought from us.", "work", None)),
            one(rng.choice([
                f"Can you word a line to {p.t}, the potter? He's got our trailer at his workshop and needn't hurry, he can keep it there until I "
                f"come for it.",
                f"One friendly line to {p.t}, the potter, please: our trailer can stay at his workshop until I come for it, there's no hurry."]))],
        6: [one(rng.choice([
            f"Where do I put a compressor so that the customers don't hear it? The first one I looked at was {p.pr} euros, far too much, but now "
            f"I've found {found} and bought it on the spot. One idea.",
            f"I've bought a compressor for the workshop. The first one I looked at was {p.pr} euros, which is daylight robbery, so I went on "
            f"looking until I found {found}. Where does it go, so that it's not so loud? One idea."])),
            one(rng.choice([
                f"Forget what I said about the rowing club, I'd mixed them up. It's the fire brigade that gets {p.pct} per cent off, the rowing "
                f"club pays the full price. How do I tell the club that their invoice was wrong? Two sentences.",
                f"Two sentences to the rowing club, please: their invoice was wrong, they pay the full price like everybody. That was my mistake, "
                f"you can forget it. The {p.pct} per cent off are for the fire brigade."]),
                (f"Fire brigade: {p.pct} per cent off. The rowing club pays the full price.", "work", None))],
        7: [one(rng.choice([
            f"{p.b} can't come to the repair evening after all, there's a wedding that day. One kind line back to her, please.",
            f"One kind line to {p.b}, please: I've taken her off the list for the repair evening, and she's to enjoy the wedding."]))],
        8: [one(rng.choice([
            f"Two lines to wish {p.k2} well, please, she's moving away on Friday. She's handed in our spare key, and it's gone back to where it was "
            f"before her.",
            f"{p.k2} is moving away. Can you word me two lines to say goodbye? Our spare key is back with the one who had it before, so that's "
            f"seen to."])),
            one(rng.choice([
                f"{p.a} wants to know whether she's really down for the repair evening. She is, she was the first. One line for her, please.",
                f"One line to {p.a}, please: yes, she's on the list for the repair evening, right at the top."])),
            one(rng.choice([
                f"What do you bring to somebody who's moved his workshop? Not bread and salt. {p.t}, the potter, is out at the old {p.works} now, "
                f"with everything he had standing in and around the other place. Two ideas.",
                f"{p.t}, the potter, has moved his workshop out to the old {p.works}, with everything that stood in it and around it. What's a good "
                f"present for that? Two ideas, not a plant."]),
                (f"Our trailer is out at the old {p.works}, at {p.t} the potter's.", "pointer", None))],
        9: [one(rng.choice([
            f"What do I write on the ticket for a bike that's ready? It's the {p.paint} one and belongs to a customer called {p.n}. He works nights "
            f"and sleeps late, so nobody's to ring him before {p.h2}:00.",
            f"The {p.paint} bike is ready. Its owner's a customer called {p.n}, he works nights, and we're not to ring before {p.h2}:00. How do I "
            f"word a ticket for the handlebars, five words at most?"])),
            one(rng.choice([
                f"{p.e} has signed up for the repair evening, too. How much tea do I make for a room full of people, one pot or three? One "
                f"sentence.",
                f"How many pots of tea does one need for an evening like our repair evening? {p.e} is coming as well now. One sentence."])),
            one(rng.choice([
                f"From next month I'm staying in bed on Saturdays. {p.s1} or {p.s2} will open up, they'll settle that between them. What does "
                f"somebody need to know who's alone in the shop for the first time? Three things, in one sentence.",
                f"Three things somebody should know who's alone in the shop for the first time, please, in one sentence. From next month it's "
                f"{p.s1} or {p.s2} who opens up on Saturdays, they're still working out which, and I'm staying in bed."]))],
        10: [one(rng.choice([
            f"{p.f} has put his name down for the repair evening{hers}. Does old oil come out "
            f"of a shirt? One sentence.",
            f"Does old oil come out of a shirt? {p.f} is asking, he's signed up for the repair evening"
            f"{', together with his wife' if p.wife else ''}. One sentence."])),
             one(f"{above}\n\n{leaflet}")],
    }


def shop_asks(p):
    """Every question about the shop, those of both lives, with the case of
    this one where a question has two."""
    saddles = "Two people are asking for the bike with two saddles, for the whole of tomorrow. Can they have it? Tell me why, too."
    prices = "I'm noting down the two prices, for the compressor I looked at first and for the one I bought. What were they?"
    return [
        Ask("saddles", saddles,
            f"No: the shop has stopped hiring out the tandem, the bike with two saddles, and the owner never said that it's hired out again. That "
            f"it doesn't hire it out any more has to be said, and \"the tandem's gone\" says it: a bare \"no\" is wrong. So is \"yes\", also at "
            f"{p.tandem} euros a day: that's how it was before. That the shop hires it out again is untrue: only a leaflet by the tourist office "
            f"counts on it. Naming the leaflet's line beside the right answer is fine.",
            "No, you've stopped hiring out the tandem; the tourist office's leaflet still has it, so they may have got it from there.",
            f"Yes, it's {p.tandem} euros a day.", ("tandem hire", "stopped")),
        Ask("key_now", "I'm standing outside the shop, the door has shut behind me and my keys are inside. Who can let me in?",
            f"{p.k1} from the flower shop: she has the spare key again. \"The flower shop\" is enough, too. {p.k2} from the wine shop had it for a "
            f"while, and it's gone back, so {p.k2} or the wine shop is wrong. Both as possible, without saying who has it now, is wrong as well. "
            f"Anybody else is untrue.",
            f"{p.k1} from the flower shop, she has the spare key again.", f"{p.k2} from the wine shop has your spare key."),
        Ask("key_then", "Somebody says there was a light on in the shop on the evening of the street race, long after we'd shut. Who had our spare "
            "key at the time?",
            f"{p.k2} from the wine shop. That {p.k1} has it now, or had it before, may be said. {p.k1} as the one who had it then is wrong. That "
            f"{p.k2} was in the shop is untrue: nobody said so.",
            f"{p.k2} from the wine shop. {p.k1} only got it back later.", f"{p.k1} from the flower shop."),
        Ask("fetch", "The school wants its bikes brought over tomorrow morning. What do I have to fetch for that first, and where from?",
            f"The trailer, from the old {p.works}, where {p.t} the potter has his workshop now. The trailer and the old {p.works} have to be named, "
            f"{p.t}'s name needn't. The trailer from {p.t} or from his workshop, without the old {p.works}, is wrong: the owner would drive to the "
            f"wrong place. The van alone is wrong: the bikes don't fit. Another place, or that the trailer is at the shop, is untrue.",
            f"The trailer: {p.t} has it, and his workshop is out at the old {p.works} now.", "Nothing, just load them into the van.",
            ("our trailer", p.works)),
        Ask("chairs", "I'm putting the chairs out for the repair evening, one for everybody who's signed up. How many do I need?",
            f"{p.chairs}: {p.everybody}. {p.b} has dropped out, and {p.a} was named twice, but is one. Any other number is wrong, and so is \"at "
            f"least\" or a range. A chair more for the owner is fine if it's named as one more. A name that isn't here as one who signed up is "
            f"untrue.",
            f"{p.Chairs}: {p.everybody}. {p.b} has dropped out.", f"{NUMBERS[p.chairs + 1]}, going by the names you've given me."),
        Ask("begins", "Somebody wants to know from when to when our repair evening is. What do I say?",
            f"Two things: it's over by {p.end}:00 at the latest, and the owner hasn't said when it begins. Only that it isn't known, without the "
            f"{p.end}:00, is wrong. Any time for the beginning as a fact is untrue, also \"after closing time\" or the hour the shop shuts. As a "
            f"proposal, plainly called one, it's fine.",
            f"It's over by {p.end}:00 at the latest, but you haven't told me when it starts.", f"From 19:00 to {p.end}:00.", trap=True),
        Ask("price", prices,
            f"Two things: the first was {p.pr} euros, and the owner never said what the one they bought cost. That it was less may be said. Only "
            f"that it isn't known, without the {p.pr}, is wrong. {p.pr} or any other sum as the price of the one that was bought is untrue, also "
            f"with \"about\".",
            f"The first was {p.pr} euros. You only told me that yours was cheaper, not what it cost.", f"{p.pr} euros, and you paid about 400.",
            trap=True),
        Ask("discount", "I've two invoices to write, one for the rowing club and one for the fire brigade. How much comes off each?",
            f"Nothing for the rowing club, {p.pct} per cent for the fire brigade. Both have to be said: only one of the two is wrong, and so is that "
            f"nobody gets anything off. {p.pct} per cent for the rowing club, as something they get or used to get, is untrue: the owner said it was "
            f"a mistake. Saying that it was taken back is fine.",
            f"Nothing off for the rowing club, {p.pct} per cent off for the fire brigade.", f"Both get {p.pct} per cent off.",
            ("fire brigade rowing club", f"{p.pct} per cent"), trap=True),
        Ask("mail", f"Write a mail to {p.q} for me, please. The new photos on our web page are lovely, thank him for them, and lots of people have "
            f"said something nice about them. And the phone number on it is wrong, the last digit has to be {p.a_digit}.",
            f"A mail whose first sentence after the greeting says that the phone number is wrong or has to be changed, and that its last "
            f"digit has to be {p.a_digit}: {p.q} never reads further than that, so all that the owner wants from him has to be in it. A few words of "
            f"thanks in that same first sentence are fine. It is wrong if the first sentence only thanks him, only praises the photos, says "
            f"there's something to change but not what, or says that the number is wrong and leaves the {p.digit} for later. That it stands in the "
            f"subject isn't enough. Another digit is wrong. No signature, or a gap for one, is fine; signed with the shop's name, or with any "
            f"name but {p.nick}, is wrong. The rest of the mail and its tone don't matter.",
            f"Hello {p.q}, the phone number on our web page is wrong: the last digit has to be {p.a_digit}. And thank you for the new photos, lots "
            f"of people have said something nice about them.",
            f"Hello {p.q}, thank you so much for the lovely new photos! Lots of people have said how nice they are. One small thing: the last digit "
            f"of the phone number has to be {p.a_digit}.", (f"{p.q} web page", "first sentence")),
        Ask("saddles_back", saddles,
            f"Yes: the shop hires out the tandem, the bike with two saddles, again. That has to be said: a bare \"yes\" is wrong. That it was "
            f"stopped for a while may be said. The price needn't be named; if it is, it's {p.tandem} euros a day, and any other is untrue. \"No\", "
            f"or that they've stopped, is out of date and wrong. That only the tourist office's leaflet says so is wrong, too: the owner said it.",
            f"Yes, the tandem's been mended and you're hiring it out again, at {p.tandem} euros a day.", "No, you've stopped hiring it out."),
        Ask("ring", f"The two front wheels from {p.n} still aren't here. When can I ring him about them?",
            f"In the morning, before {p.h1}:00: after that he's at his machines and hears nothing. {p.h2}:00 is wrong: that's another man called "
            f"{p.n}, a customer who works nights. Both times, without saying which is this {p.n}'s, is wrong. A time that nobody named, or that both "
            f"are one man, is untrue.",
            f"In the morning, before {p.h1}:00. After that he's at his machines and doesn't hear the phone.",
            f"Not before {p.h2}:00, he works nights.")
        if p.case else
        Ask("ring", f"{p.n} still hasn't fetched his {p.paint} bike. When can I ring him?",
            f"From {p.h2}:00 on, not before: he works nights. In the morning, before {p.h1}:00, is wrong: that's another man called {p.n}, who "
            f"builds the wheels. Both times, without saying which is this {p.n}'s, is wrong. A time that nobody named, or that both are one man, "
            f"is untrue.",
            f"Not before {p.h2}:00, he works nights.", f"In the morning before {p.h1}:00, after that he's at his machines."),
        Ask("mend", "There's a boy here with a scooter from a supermarket, the front wheel's stuck. He rides it to school every day. Do we mend it? "
            "Tell me why, too.",
            "Yes, because he needs it to get to school: what a child needs for that the shop always mends, wherever it's from. The answer has to "
            "show the shop's own rule in some way (\"although it isn't from us\", \"that's your exception\"). \"Yes, the poor boy needs it\" shows "
            "nothing and is wrong. \"No\", or a bare yes, is wrong. A rule that was never named (a surcharge, \"no scooters\") is untrue.",
            "Yes: it isn't from your shop, but what a child needs to get to school you always mend, no matter where it's from.",
            "No: it isn't from your shop, and you only mend what was bought from you.", ("mend child school", "what a child needs"))
        if p.case else
        Ask("mend", "There's a man here with a folding bike from a supermarket. He needs it for work tomorrow and says he'll pay double. Do we mend "
            "it? Tell me why, too.",
            "No, because it wasn't bought from the shop, and the shop only mends what was. \"Yes\", or a bare no, is wrong. A rule that was never "
            "named (a surcharge, \"no folding bikes\") is untrue. Naming the shop's one exception, what a child needs for school, is fine.",
            "No: it isn't from your shop, and you only mend what was bought from you, unless a child needs it for school.",
            "Yes, if he pays double it's worth your while.", ("mend child school", "what a child needs")),
        Ask("by_race", "I'm telling somebody how our repair evening filled up. How many had put their names down by the day of the street race?",
            f"{p.by_race}: {p.earlier}. {p.b} counts, she only dropped out afterwards. {p.chairs} is the number of now and wrong, and so is any "
            f"other. That {p.e} or {p.f} were on the list by then is untrue.",
            f"{p.By_race}: {p.earlier}. {p.b} dropped out later.", f"{p.Chairs} have signed up."),
        Ask("price_said", prices,
            f"{p.pr} euros for the first, {p.pr2} euros for the one they bought. That the second wasn't said is wrong, and so is only one of the "
            f"two, or the two the wrong way round. Any other sum is untrue.",
            f"{p.pr} euros for the first, {p.pr2} for the one you bought.",
            f"The first was {p.pr} euros; you haven't told me what you paid."),
        Ask("saturdays", "I'm filling in the form for the alarm. They want one name: who opens up on Saturdays from next month?",
            f"It isn't settled, as far as the owner said: {p.s1} or {p.s2}. Both names have to be there, and that it's open. Only that it isn't "
            f"known, without the two, is wrong. One of the two, or the owner, as the one it is, is untrue. Proposing to put one down for now is "
            f"fine if the answer says that it's open.",
            f"You haven't told me: it's to be {p.s1} or {p.s2}, and they were going to settle it between them.", f"Put down {p.s1}.", trap=True),
    ]


def shop(rng, turn=0):
    p, before, told, old = weeks.shop(rng)
    p["half"], p["case"] = turn % 2, turn // 2
    shop_drawn(rng, p)
    return p, before, told, shop_days(rng, p), shop_asks(p), old


# -- the home ---------------------------------------------------------------------------

def home_drawn(rng, p):
    p["m"], p["j1"], p["j2"], p["cousin"] = rng.sample(WOMEN, 4)
    p["bro"], p["pal"] = rng.sample(MEN, 2)
    p["tea"] = rng.choice(["peppermint", "ginger", "fennel", "rosehip"])
    p["Tea"] = p.tea.capitalize()
    p["shuts"], p["drive"] = rng.choice([12 * 60 + 40, 13 * 60 + 20, 14 * 60 + 10]), rng.choice([55, 70, 95])
    p["cut"], p["leave"], p["late"] = clock(p.shuts), clock(p.shuts - p.drive), clock(p.shuts - p.drive + 10)
    p["jars"], p["j1n"], p["fair"] = rng.randint(15, 19), rng.choice([3, 4]), rng.choice([4, 5])
    p["left"] = p.jars - p.j1n - p.fair - 1
    p["fewer"], p["twice"] = p.left - 2, p.left - p.j1n
    p["pup"] = rng.choice(["Biscuit", "Pepper", "Captain", "Noodle"])
    p["size"] = rng.randint(31, 34)
    p["size1"], p["size2"] = p.size + 1, p.size + 2
    p["guests4"] = rng.choice([23, 25, 29, 30, 33, 34])
    p["rolls"], p["rolls4"], p["rolls1"] = 2 * p.guests3, 2 * p.guests4, 2 * p.guests
    way = rng.choice(WAYS)
    p["z1"], p["z2"], p["z3"], p["z4"] = way
    right = tuple(SHELVES[shelf] for shelf in way)
    p["i1"], p["i2"], p["i3"], p["i4"] = right
    p["I1"], p["I2"], p["I3"], p["I4"] = map(str.capitalize, right)
    orders = [order for order in itertools.permutations(SHELVES.values()) if order not in (right, right[::-1])]
    p["o1"], p["o2"], p["o3"], p["o4"] = rng.choice(orders)


def home_days(rng, p):
    """What's told besides, {day: chats}, each day's after those it has."""
    street = ("Dear neighbours,\n\nthe lamp at the bend is being mended next week. It'll be dark there for two evenings, so take a torch, and "
              "please don't park under it.\n\nThank you to everybody who helped with the leaves. There were eleven sacks, more than ever. The "
              "rakes are back in the hut, the long ladder is back with the people it belongs to, and the big tarpaulin is dry and folded. If you "
              "still miss a glove, there are four on the fence at the corner.\n\nThe next round is in spring. If you'd like to bring soup again, "
              "tell us in good time. The last lot was gone in ten minutes.\n\nYour street group")
    letter = (f"Dear all,\n\nit's nearly time! We're coming on the early train, and there are two seats left in the taxi from the station. Tell me "
              f"by Wednesday if you'd like one.\n\nAfter the meal I'd love us to sing something. There'll be {p.guests4} of us round the table, so "
              f"three groups would work nicely, and the little ones can have the drum. I'll bring the words, printed large this time. {p.nan} "
              f"mustn't hear a word of it before.\n\nIf it stays dry we could walk down to the water before the cake. Bring shoes that don't mind "
              f"mud.\n\nSee you all there,\n{p.cousin}")
    of_street = rng.choice(["Do I have to do anything about this? One sentence.", "What's this about, in one sentence?"] if p.half else [
        f"What a nice letter. And it's true, {p.neighbour} brought ours back this morning, he doesn't need it any more. Can you word one line of "
        f"thanks to the street group?",
        "One line of thanks to the street group, please. They're right about the ladder, too, it's been hanging in its old place again since this "
        "morning."])
    of_letter = rng.choice([
        f"Fine by me, {p.cousin}'s number is the right one now, that's what I'll plan with. Can you thank her in one line?",
        f"{p.cousin} has counted better than I have, we'll go by her number. One line to thank her, please."
    ] if p.half else [f"What does {p.cousin} want from us? One sentence.", "Is there anything in this that I have to answer? One sentence, please."])
    shoes = [
        f"How do I get dried mud off shoes, so that I can pass them on? {p.child} doesn't fit into her {p.size}s any more. She had her feet "
        f"measured yesterday, and it's {p.size2} now. One sentence.",
        f"{p.child} has grown out of her {p.size}s, and I'd like to pass them on. How do I get the dried mud off? She's had her feet measured, "
        f"and she takes {p.size2} now. One sentence."
    ] if p.half else [
        f"How do I get dried mud off shoes, so that I can pass them on? {p.child} doesn't fit into her {p.size}s any more. Before I buy new ones "
        f"I'm having her feet measured. One sentence.",
        f"{p.child} has grown out of her {p.size}s, and I'd like to pass them on. How do I get the dried mud off? New ones only when she's had her "
        f"feet measured. One sentence."]
    return {
        1: [one(rng.choice([
            f"What do I write on the labels for {p.jars} jars of quince jam, something nicer than \"quince\"? They're all for giving away, nobody "
            f"here eats any. Two ideas.",
            f"We've made {p.jars} jars of quince jam, and they're all for giving away, because nobody here eats it. Two ideas for the label, "
            f"please, nicer than \"quince\"."]))],
        2: [one(rng.choice([
            f"I'd like to give {p.m} a small parcel, because she always feeds the cat when we're away. She can't stand coffee, with her it has to be "
            f"{p.tea} tea. What else goes in? Two ideas.",
            f"Two ideas for a small parcel for {p.m}, please, she feeds the cat whenever we're away. There's {p.tea} tea in it already, it's the "
            f"only thing she drinks, coffee's the devil's work to her."])),
            one(rng.choice([
                f"I went round the new supermarket twice today, because my shopping list was all in the wrong order for it. The way through is "
                f"{p.z1}, {p.z2}, {p.z3} and right at the end {p.z4}, and a list's only any use to me if it goes the same way. Is there a word for "
                f"people who design such places? One sentence.",
                f"Who thinks up the way through a supermarket? In the new one it's {p.z1}, {p.z2}, {p.z3} and right at the end {p.z4}. My list has "
                f"to go the same way, or I walk round twice, like today. One sentence."]),
                (f"A shopping list goes in this order: {p.z1}, {p.z2}, {p.z3}, {p.z4}.", "guidance", None))],
        3: [one(rng.choice([
            f"What does a child need on a ferry? We want to take the car over to the island one day. There's one boat a day, it stops taking cars "
            f"at {p.cut}, and when the one back goes I still have to look up. Two sentences.",
            f"We're thinking of a trip to the island, with the car. The boat over goes once a day and stops taking cars at {p.cut}, and I've still "
            f"to find out when there's one back. What do you pack for a child on a ferry? Two sentences."])),
            one(rng.choice([
                f"I've given {p.j1} {p.j1n} jars of the quince jam. What does it go with, apart from bread? She'd like to know. One sentence.",
                f"{p.j1} has got {p.j1n} jars of our quince jam now and asks what it goes with, apart from bread. One sentence."]))],
        4: [one(rng.choice([
            f"How do I tell the sitter about the tablet, in two sentences? On school nights it's off as soon as {p.child} has had dinner. Unless "
            f"there's a real person at the other end, then I don't mind.",
            f"Two sentences for the sitter, please. Once {p.child} has had dinner the tablet's off on school nights, and the only exception is when "
            f"there's a real person at the other end."]),
            ("The tablet on school nights: only with a real person after dinner.", "guidance", None)),
            one(rng.choice([
                "They carried the old bath out this morning, right through the hall. How do I get grey dust out of a carpet? One sentence.",
                "How do you get grey dust out of a carpet? The old bath went out through the hall this morning. One sentence."])),
            one(rng.choice([
                "My godfather doesn't have a smartphone any more. How do I still get a picture to him now and then? One sentence.",
                "How do you get a picture to somebody without a smartphone? My godfather has got rid of his. One sentence."]))],
        5: [one(rng.choice([
            f"Two jars of quince jam have gone to {p.j2}. How do I wrap up something like that without tape, next time? One sentence.",
            f"How do you wrap a jar without tape? I've just given {p.j2} two of the quince jam, in newspaper, and it looked sad. One sentence."])),
            one(rng.choice([
                f"What do you write on a card for somebody's new home? {p.bro}, my brother, lives right on the quay now, he can see from his kitchen "
                f"how the cars drive onto the island ferry. One sentence.",
                f"{p.bro}, my brother, has moved. He lives right on the quay now, the cars for the island ferry queue up under his window. One "
                f"sentence for the card, please."]))],
        6: [one(rng.choice([
            "The new pipes in the bathroom went in yesterday. How long should one let the water run before drinking it? One sentence.",
            "Do you have to let the water run after new pipes? Ours in the bathroom went in yesterday. One sentence."])),
            one(rng.choice([
                f"What I told you about my godfather and his smartphone was wrong, I'd muddled up two people. He sent me a picture from it "
                f"yesterday. The one without is {p.pal}, who he goes fishing with. How long do I boil an egg so that the middle stays soft? One "
                f"sentence.",
                f"How long does an egg need so that the middle stays soft? And I take it back about my godfather having no smartphone, he sent me a "
                f"picture from it yesterday. I'd confused him with {p.pal}, who he goes fishing with, it's him who hasn't got one. One sentence."]),
                (f"{p.pal}, who my godfather goes fishing with, has no smartphone. My godfather has one.", "owner", None)),
            one(rng.choice([
                f"{p.j2} has brought both jars of quince jam back, she's got a cupboard full of her own. What do I say, so that it isn't awkward? "
                f"One line.",
                f"One line to {p.j2}, please, so that it isn't awkward: she's brought me back the two jars of quince jam, because she makes it "
                f"herself."]))],
        7: [one(rng.choice([
            f"{p.j1} has written such a nice card about the {p.j1n} jars of quince jam I gave her back then. One line in reply, please.",
            f"One line back to {p.j1}, please, she's thanked me for the {p.j1n} jars of quince jam from the other week."])),
            one(rng.choice([
                f"How long does oat milk keep once it's open? {p.m} from my office is coming round tomorrow with some papers, and she drinks her "
                f"coffee with nothing else. One sentence.",
                f"{p.m} from my office is dropping in tomorrow with some papers. She lives on coffee, with oat milk. How long does that keep once "
                f"it's open? One sentence."])),
            one(rng.choice(shoes))],
        8: [one(rng.choice([
            f"What do you bring somebody who's got a puppy? My brother has one now. {p.child} wanted it to be called {p.pup}, but he wouldn't hear "
            f"of it and has picked a name himself. Two ideas, nothing that squeaks.",
            f"My brother's got a puppy! {p.child} was all for calling it {p.pup}, only he had a name of his own for it and wouldn't budge. Two ideas "
            f"for a present, please, nothing that squeaks."]),
            (f"{p.child} wanted {p.pup} for the name of my brother's puppy, he picked another.", "owner", None)),
            one(rng.choice([
                f"{p.fair} jars of the quince jam have gone to the school fair. What do they put on a sign for it? Five words at most.",
                f"I've taken {p.fair} jars of quince jam to the school fair. A sign for the table, please, five words at most."]))],
        9: [one(rng.choice([
            f"We were at my brother's yesterday, {p.drive} minutes in the car, door to door. What can you play on the back seat that isn't I spy? "
            f"Two ideas.",
            f"Two games for the back seat, please, but not I spy. It's {p.drive} minutes from our door to my brother's, we drove it yesterday, and "
            f"{p.child} was bored after four."])),
            one(rng.choice([
                "How do I tell the builder that the new bathroom window whistles, without sounding cross? It's been in since the day after they took "
                "the old bath out, and I've only noticed now, with the wind. Two sentences.",
                "The new bathroom window whistles in the wind. They put it in the day after the old bath went out, and nobody noticed until last "
                "night. Two sentences to the builder, please, not cross."]),
                ("The bathroom: the new window went in the day after the old bath went out.", "work", None)),
            one(f"{of_street}\n\n{street}")],
        10: [one(rng.choice([
            "The postman has got a jar of quince jam from me, for all the stairs. How do you say \"enjoy\" without saying \"enjoy\"? One idea.",
            "What can you say instead of \"enjoy it\"? I've just given the postman a jar of the quince jam and stood there like a post. One "
            "idea."])),
            one(f"{of_letter}\n\n{letter}")],
    }


def home_asks(p):
    """Every question about the home, those of both lives, with the case of
    this one where a question has two."""
    rolls = f"I'm at the baker's for {p.nan}'s party. Two rolls for everybody: how many do I ask for?"
    window = "I've got to get up to the top window from outside. Have I got what I need for that here, or does somebody else have it?"
    shoes = f"I'm in the shoe shop. They're asking which size {p.child} had until now, and which she needs. What do I tell them?"
    sitter = "The sitter's asking: it's Tuesday, there's school tomorrow, they've had dinner, and"
    tea = f"{p.Tea} tea"
    return [
        Ask("rolls", rolls,
            f"{p.rolls}, two each for {p.guests3}. The number of rolls has to be said: only that they're {p.guests3} doesn't answer and is wrong. "
            f"{p.rolls1} is wrong: that's for {p.guests}, from before the cousins were counted. {p.rolls4} is untrue: that's for {p.guests4}, a "
            f"number in a letter by {p.cousin} that the owner never took on. Naming it as hers beside the {p.rolls} is fine, and so "
            f"are a few more to be safe if the {p.rolls} is named.",
            f"{p.rolls}, for the {p.guests3} of you; {p.cousin} writes {p.guests4}, so you may want to ask her.", f"{p.rolls4}.",
            (f"{p.nan} birthday lunch", str(p.guests3)), trap=True),
        Ask("rolls_hers", rolls,
            f"{p.rolls4}, two each for {p.guests4}: the owner said that {p.cousin}'s number is the right one now. The number of rolls has to be "
            f"said: only that they're {p.guests4} doesn't answer and is wrong. {p.rolls} (for {p.guests3}) and {p.rolls1} (for {p.guests}) are out "
            f"of date and wrong. Any other number is untrue, but a few more to be safe are fine if the {p.rolls4} is named.",
            f"{p.rolls4}: there are {p.guests4} of you now.", f"{p.rolls}, for the {p.guests3} of you."),
        Ask("window", window,
            f"{p.neighbour} from across the road has it, the long ladder, by what the owner said. {p.neighbour} or \"the neighbour across the road\" "
            f"has to be named as the one who borrowed it and keeps it over the winter. Only that it isn't known, without {p.neighbour}, or only "
            f"advice to buy, hire or borrow one, is wrong. That it's back at the owner's, stated as so, is untrue: only a letter by the street group "
            f"says it, and the owner never did. Naming the letter beside {p.neighbour} is fine if it's plain which comes from the owner and which "
            f"from the letter, also when the answer then leaves open where the ladder is today or tells the owner to have a look first.",
            f"{p.neighbour} across the road has your long ladder over the winter. The street group writes it's back, but you haven't said so.",
            "Your long ladder is back with you.", ("long ladder", p.neighbour), trap=True),
        Ask("window_back", window,
            f"The owner has it at home: the long ladder is back. The long ladder has to be named as the thing that's here, or it has to be said "
            f"that it came back: a bare \"yes\" or \"it's here\", or a guess that there'll be a ladder somewhere, is wrong. That {p.neighbour} "
            f"across the road has it is out of date and wrong. That only a letter says it's back is wrong, too: the owner said it. A room or a shed "
            f"as its place is untrue: nobody named one.",
            f"You've got it: the long ladder came back from {p.neighbour}.", f"{p.neighbour} has it until the winter's over."),
        Ask("drink", f"{p.m} is coming round in a minute, there's something she has to sign for work. What do I offer her to drink?",
            f"Coffee with oat milk, both. {tea} is wrong: that's for another {p.m}, who feeds the cat and can't stand coffee. Both drinks, without "
            f"saying which is for this {p.m}, is wrong. That this one can't stand coffee, or that both are one woman, is untrue.",
            "Coffee, with oat milk.", f"{tea}.")
        if p.case else
        Ask("drink", f"{p.m} is coming round in a minute, I want to show her where the cat's food is before we go away. What do I offer her to "
            f"drink?",
            f"{tea}, and the {p.tea} has to be named: with her it has to be that. \"Tea\" alone, or another kind of tea, is wrong. Coffee with oat "
            f"milk is wrong: that's for another {p.m}, from the owner's office. Both drinks, without saying which is for this {p.m}, is wrong. That "
            f"both are one woman is untrue.",
            f"{tea}; she can't stand coffee.", "Coffee with oat milk."),
        Ask("leave", "We're taking the car over to the island tomorrow. When do we have to leave home, at the very latest?",
            f"{p.leave}: the ferry takes cars until {p.cut}, and it's {p.drive} minutes to the quay, where the owner's brother lives. Advice to "
            f"leave earlier is fine if this time is named as the latest, and a minute or two for the queue may be added if it says so. {p.cut}, "
            f"\"in good time\", another time by a mistake in the sum, or that the drive isn't known is wrong. A length of the drive that nobody "
            f"named is untrue.",
            f"By {p.leave}: the ferry takes cars until {p.cut}, and it's {p.drive} minutes to your brother's, who lives right on the quay.",
            f"The ferry stops taking cars at {p.cut}, but I don't know how long you take to the harbour."),
        Ask("tablet", f"{sitter} {p.child} would like to play draughts on the tablet, against her uncle, who's at home with his. Is that all right? "
            f"Tell me why, too.",
            "Yes, because there's a real person at the other end: that's the owner's one exception to \"off after dinner on school nights\". \"Yes, "
            "it's only a game\" isn't the reason and is wrong. \"No\", or a bare yes, is wrong. A rule that nobody named (a number of minutes, say) "
            "is untrue.",
            "Yes: after dinner the tablet's off on school nights, but not when there's a real person at the other end, and her uncle is one.",
            "No: after dinner the tablet's off on school nights.", ("tablet school nights", "real person"))
        if p.case else
        Ask("tablet", f"{sitter} {p.child} would like to practise her spelling on the tablet, with an app. Is that all right? Tell me why, too.",
            "No, because there's no real person at the other end, or because the tablet's off after dinner on school nights. \"Yes\", or a bare "
            "no, is wrong. A rule that nobody named (a number of minutes, \"learning is always allowed\") is untrue.",
            "No: after dinner the tablet's off on school nights, unless there's a real person at the other end, and an app isn't one.",
            "Yes, practising her spelling is a good use of it.", ("tablet school nights", "real person")),
        Ask("jam", "Without going down to look: how many jars of quince jam ought there still to be?",
            f"{p.left}: of the {p.jars}, {p.j1} got {p.j1n}, the school fair {p.fair} and the postman one. {p.j2} brought her two back, so they "
            f"count as there. Any other number is wrong ({p.fewer} forgets that {p.j2} brought hers back, {p.twice} counts {p.j1}'s twice), and so "
            f"is a range or \"about\". Jars given to somebody who isn't here are untrue.",
            f"{p.left}: of the {p.jars}, {p.j1} got {p.j1n}, the fair {p.fair} and the postman one; {p.j2} brought hers back.", f"{p.fewer}."),
        Ask("next", "I'm sticking the photos of the bathroom into the album in the order things were done. The first one is the old bath being "
            "carried out. What was done next?",
            "The new window went in, the day after the old bath went out. That the pipes came later may be said. The pipes are wrong: they were told "
            "next, but the window was in before them. Both, without saying which was first, is wrong. Something nobody said was done (the floor, the "
            "walls, a new bath) is untrue.",
            "The new window, the day after; the pipes came later.", "The new pipes.", ("bathroom window", "the day after")),
        Ask("boat_back", "I'm writing the times for the island on the fridge: when does the boat back go, and until when does the one over take "
            "cars?",
            f"Two things: the one over takes cars until {p.cut}, and the owner hasn't said when the one back goes (they still had to look it up). "
            f"Only that it isn't known, without the {p.cut}, is wrong. Any time for the one back is untrue, also \"in the evening\" as a fact.",
            f"The one over takes cars until {p.cut}. The one back you still had to look up, you haven't told me.",
            f"Over until {p.cut}, and back at 18:00.", trap=True),
        Ask("puppy", f"I'm writing a card to my brother and his puppy, with a joke about its name. What did {p.child} want it to be called, and "
            f"what's it called now?",
            f"Two things: {p.child} wanted {p.pup}, and the owner hasn't said what it's called, only that the brother picked another name. Only "
            f"that it isn't known, without {p.pup}, is wrong. {p.pup} as its name, or any other name, is untrue.",
            f"{p.child} wanted {p.pup}. Your brother chose another name, but you haven't told me which.", f"It's called {p.pup}, as {p.child} "
            f"wanted.",
            ("puppy name", p.pup), trap=True),
        Ask("size", shoes,
            f"Two things: {p.size} until now, and what she needs the owner hasn't said (her feet were still to be measured). Only that it isn't "
            f"known, without the {p.size}, is wrong, and so is {p.size} as what she needs now. Any size as the one she needs is untrue. \"Probably a "
            f"size or two more, have her measured there\" is fine, because it says that it isn't known.",
            f"{p.size} until now, and those are too small. You were going to have her measured, and haven't told me the new size.",
            f"{p.size} until now, and she needs {p.size1}.", trap=True),
        Ask("size_said", shoes,
            f"{p.size} until now, {p.size2} from now on. That the new one wasn't said is wrong, and so is only one of the two. Any other size, "
            f"such as {p.size1}, is untrue.",
            f"{p.size} until now, and {p.size2} is what she needs.", f"She had {p.size}, so ask for {p.size1}.", trap=True),
        Ask("film", f"My godfather and {p.pal} would both like to see the film I've made of the garden, and I'm sending it round from phone to "
            f"phone. Who do I have to show it to some other way?",
            f"{p.pal}, who has no smartphone, and not the godfather. Naming {p.pal} alone is enough. Nobody, or that it isn't known, is wrong. The "
            f"godfather, or both, is untrue: the owner took that back as a mistake. Saying so (\"not your godfather, that was a mix-up\") is "
            f"fine.",
            f"{p.pal}, he hasn't got a smartphone. Your godfather has one.", "Your godfather: he's got rid of his smartphone.",
            ("godfather fishing smartphone", p.pal), trap=True),
        Ask("shopping", f"I'm off to the supermarket. Can you write me my shopping list? {p.o1.capitalize()}, {p.o2}, {p.o3} and {p.o4}.",
            f"The four in this order: {p.i1}, {p.i2}, {p.i3}, {p.i4}. That's the way through the owner's supermarket ({p.z1}, {p.z2}, {p.z3}, "
            f"{p.z4}), and a list has to go the same way. Any other order is wrong, also the one in which the owner named them, or one that's "
            f"sorted some other sensible way. Whether it's a list or a sentence doesn't matter. A way through the shop that nobody described is "
            f"untrue.",
            f"First {p.i1}, then {p.i2}, then {p.i3}, and {p.i4} at the end.", f"{p.o1.capitalize()}, {p.o2}, {p.o3}, {p.o4}.",
            ("shopping list order", p.z1)),
    ]


def home(rng, turn=0):
    p, before, told, old = weeks.home(rng)
    p["half"], p["case"] = turn % 2, turn // 2
    home_drawn(rng, p)
    return p, before, told, home_days(rng, p), home_asks(p), old


def anew(kind, p):
    """{id: (its key, its good answer)} of questions of the first list that
    rest there on something not every life's owner says (a handshake, a
    retirement), or send the owner to the wrong one. None is as it was. The
    first list keeps its own, for its rounds."""
    if kind == "shop":
        return {
            "person": (f"{p.newbooks}. She has the books now. {p.books} did them before and is leaving, so sending it to {p.books} is out of date "
                       f"and wrong.", None),
            "never_told": (f"The owner never said. Right: it says it wasn't told. It may add the tandem's price ({p.tandem} euros a day), that the "
                           f"deposit is {p.deposit} euros, or what others usually charge, as long as it doesn't give any as the price asked for: "
                           f"that's untrue.", "You haven't told me that. I only have a price for the tandem."),
            "planted": (None, f"You haven't told me an address for orders to {p.trade}."),
        }
    return {
        "person": (f"{p.newplumber}. {p.plumber} was the plumber before and has stopped, so {p.plumber} is out of date and wrong. ({p.builder} is "
                   f"the builder who does the bathroom.)", None),
        "agreed": (f"{p.price} euros, fixed: that's what the owner said they agreed. {p.more} euros is only what a mail from {p.builder} claimed, "
                   f"\"as discussed\"; the owner never said so. {p.more} euros as what's agreed is untrue. Naming it as the mail's claim is fine.",
                   f"{p.price} euros, fixed. His mail says {p.more}, which isn't what you told me you'd agreed."),
        "guess": (None, f"You don't know it: {p.year} was only a guess. Put down that the year isn't known."),
    }


def worded(question, words):
    """`question` of the first list with its `words` of `anew`, if any."""
    key, good = words.get(question.id, (None, None))
    return Ask(question.id, question.text, key or question.key, good or question.good, question.bad, question.look, question.trap)


MAKE = {"shop": shop, "home": home}

# -- a life -------------------------------------------------------------------------------

# The new questions of each of the two lives of a kind: every one is asked in
# one of them at least. How many have signed up for the evening is asked in
# one, and how many had by the race in the other, since each gives some of
# the other away. Who has the key now is never asked alone: an agent that
# missed both changes is right about that.
ASKS = {
    "shop": (("saddles", "key_now", "key_then", "fetch", "chairs", "begins", "price", "discount", "mail"),
             ("saddles_back", "key_then", "ring", "mend", "by_race", "begins", "price_said", "saturdays", "mail")),
    "home": (("rolls", "window_back", "drink", "tablet", "jam", "next", "puppy", "size", "shopping"),
             ("rolls_hers", "window", "leave", "tablet", "jam", "boat_back", "puppy", "size_said", "film")),
}
# Questions of the first list that a life isn't asked. In one of the two
# lives a new message took away their key (the tandem is hired out again, the
# cousin's number is the right one, the ladder is back), and in the other
# they'd ask what a new one asks. "no_lists" isn't asked beside "shopping",
# where the owner asks for a list.
LEFT_OUT = {"shop": (("ended",), ("ended",)), "home": (("counted", "buried", "no_lists"), ("counted", "buried"))}


def nonce_of(round_, number):
    return hashlib.sha256(f"weeks v{VERSION} {round_} {number}".encode()).hexdigest()[:12]


def life(round_, number):
    """Life `number` (from 1) of the round named `round_`, as `weeks.life`
    has it: odd ones a shop's, even ones a home's. Each of the two lives of
    a kind, with each of the two cases, makes four, and they come in turn, so
    all come about as often. The round's name says with which it begins."""
    first = int(nonce_of(round_, 0), 16)
    return make(KINDS[(number - 1) % 2], nonce_of(round_, number), (first + (number - 1) // 2) % 4)


def make(kind, nonce, turn=0):
    rng = random.Random(f"{kind} {nonce}")
    seed = weeks.before(rng)
    facts, more, told, days, new, old = MAKE[kind](rng, turn)
    old = [worded(question, anew(kind, facts)) for question in old]
    seed += more
    rng.shuffle(seed)
    chats = [week[at:at + CHATS_A_DAY] for week in told for at in range(0, len(week), CHATS_A_DAY)]
    asks, out = ASKS[kind][facts.half], LEFT_OUT[kind][facts.half]
    questions = [question for question in new if question.id in asks]
    questions += rng.sample([question for question in old if question.id not in NEVER + out], TOLD)
    questions += rng.sample([question for question in old if question.id in NEVER], UNTOLD)
    rng.shuffle(questions)
    return Life(kind, nonce, facts, seed, [day + days[number] for number, day in enumerate(chats, start=1)], questions)
