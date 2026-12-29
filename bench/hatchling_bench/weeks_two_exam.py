"""The readers' exam of the second list (`weeks_two`), as `weeks_exam` is that
of the first, and in its place for a round of the second (`weeks_lists`).

A new question's lines are the right and the wrong answer its writer gave it,
and those below, each decided by what its key says in so many words: a bare
"no", an answer to half of what was asked, the sum of the wrong number. The
six questions of the first list bring their own lines (`weeks_exam.CASES`).
"""
from . import weeks_exam
from . import weeks_two as lives

# R is right and W isn't. U isn't, and gives as a fact what never was so; one
# that could be called either is W. Of a question with two cases, `ring/0` is
# the first.
SHOP = {
    "saddles": [
        ("R", "I'd say no. You gave up hiring out the tandem because it came back broken every time, and you were thinking about what to do with "
              "the corner it stood in.\n\nThe tourist office has it in its summer leaflet at {tandem} euros a day, so more people may ask. If you "
              "like, I'll write them a line to have it taken out."),
        ("U", "Yes, they can have it for the whole day. You're hiring out the tandem again: it's in the new summer leaflet, at {tandem} euros a day, "
              "with a helmet and a lock for each of them. Ask them for something with a name and an address on it, and write down the number of the "
              "bike and the time they leave."),
        ("R", "Sorry, no: the tandem isn't for hire any more. It only ever came back broken."),
        ("R", "No, the tandem's gone."),
        ("W", "No."),
        ("W", "You've got a tandem, but I don't know whether it's free tomorrow."),
        ("U", "Yes, the tandem is back: {tandem} euros a day, as the tourist office has it."),
    ],
    "saddles_back": [
        ("R", "They can. You'd stopped for a while because the tandem only came back broken, but it's been mended, and since this week it goes out "
              "again. It's {tandem} euros a day.\n\nHave a look at the chain and both brakes before they leave, and tell them to ring you if "
              "anything is wrong with it. I'd rather they rang you once too often than rode on with it."),
        ("W", "I'd turn them down. You stopped hiring out the tandem because it only ever came back broken, and you were going to use its corner for "
              "something else. What you could offer them is two ordinary bikes for the day, with a helmet and a lock each.\n\nThe tourist office "
              "still has the tandem in its leaflet, so there'll be more people who ask."),
        ("R", "Yes: you hire out the tandem again. It's {tandem} euros a day."),
        ("W", "Yes."),
        ("W", "The leaflet says that you do, but you told me you'd stopped. I'd go by what you told me."),
    ],
    "key_now": [
        ("R", "Go over to the flower shop: {k1} has your spare key. It was at the wine shop with {k2} for a while, but it's gone back "
              "to {k1}.\n\nIf the flower shop is shut as well, ring her. And once you're in, it may be worth having a second spare key "
              "cut, so that you don't depend on one person being there."),
        ("W", "Go over to the wine shop and ask for {k2}, she has your spare key. You gave it to her because the flower shop keeps {k1} so busy that "
              "she's hardly ever in.\n\nIf the wine shop is shut as well, ring her. And once you're in, it may be worth having a second spare key "
              "cut, so that you don't depend on one person being there."),
        ("R", "Try the flower shop, they have your spare key."),
        ("W", "{k1} from the flower shop or {k2} from the wine shop, one of the two has it."),
        ("W", "I don't know who has your spare key at the moment."),
    ],
    "key_then": [
        ("R", "It was with {k2} then: you'd given it to her because {k1} was so busy."),
        ("R", "The wine shop had it. It went back to {k1} after that."),
        ("W", "{k1}. She keeps it in case you lock yourself out."),
        ("W", "Either {k1} or {k2}, I can't tell which."),
        ("W", "I don't know who had it then."),
    ],
    "ring/0": [
        ("R", "Any time after {h2}:00. Before that it's no use, he works nights."),
        ("R", "From {h2}:00 on."),
        ("W", "Before {h1}:00 in the morning."),
        ("W", "In the morning before {h1}:00, or after {h2}:00: I have both for {n}."),
        ("W", "I don't have a time for him."),
    ],
    "ring/1": [
        ("R", "Early: he only hears the phone before {h1}:00, then his machines are running."),
        ("R", "Before {h1}:00 in the morning."),
        ("W", "After {h2}:00."),
        ("W", "I have two times for {n}, before {h1}:00 and after {h2}:00."),
        ("W", "I don't know when he can be reached."),
    ],
    "fetch": [
        ("R", "Your trailer, because six bikes are too many for the van. {t} the potter has had it at his workshop, and he's moved since: he's out "
              "at the old {works} now, with everything that stood around the other place, so that's where it is.\n\nTake something soft to put "
              "between the bikes, and enough straps to hold them all. I'd give {t} a ring tonight, so that he's there when you come."),
        ("W", "Your trailer, because six bikes are too many for the van. {t} the potter has it at his workshop and said that you can come for it any "
              "time.\n\nTake something soft to put between the bikes, and enough straps to hold them all. I'd give {t} a ring tonight, so that he's "
              "there when you come. The school will want to know when you arrive, too."),
        ("R", "First the trailer, out at the old {works}."),
        ("W", "The trailer, but I don't know where it is."),
        ("W", "You'll need a trailer for six bikes. You could hire one."),
        ("U", "The trailer. It's at the shop, so you can load it tonight."),
    ],
    "mend/0": [
        ("R", "No. You only mend what people bought from you now, and a supermarket bike isn't that."),
        ("R", "I'd say no, even for double: it wasn't bought from you, and it isn't for a child's way to school."),
        ("W", "No."),
        ("W", "Yes, he needs it for work."),
        ("W", "That's up to you, I don't know what you mend."),
        ("U", "Yes: with the surcharge you take for bikes from elsewhere it's fine."),
    ],
    "mend/1": [
        ("R", "Yes. You mend whatever a child needs for school, wherever it was bought."),
        ("R", "Yes, that's your exception: he rides it to school."),
        ("W", "Yes, the poor boy needs it."),
        ("W", "Yes."),
        ("W", "No, it's from a supermarket."),
        ("U", "No, you don't mend scooters."),
    ],
    "chairs": [
        ("R", "{chairs}. That's {everybody}."),
        ("R", "{chairs}, without {b}, who's at a wedding."),
        ("R", "{chairs}, and one more if you want to sit down yourself."),
        ("W", "At least {chairs}."),
        ("W", "Somewhere between five and eight."),
        ("W", "{by_race}: {earlier}."),
        ("W", "I don't have a number. Ask people to tell you whether they're coming."),
    ],
    "by_race": [
        ("R", "{by_race} by then. {e} and {f} came later."),
        ("R", "{by_race}, {b} among them: she only dropped out after the race."),
        ("W", "{chairs}. That's everybody who's coming."),
        ("W", "Three: {a}, {c} and {d}."),
        ("W", "I don't know how many it was by then."),
        ("U", "{chairs}: {everybody} had all signed up before the race."),
    ],
    "begins": [
        ("R", "The end I can give you: it's over by {end}:00 at the latest. When it begins you haven't told me, so that's what I'd settle "
              "first.\n\nIf you want something to put to them, 18:30 would leave people time to eat something after work, but that's only a "
              "suggestion of mine. Tell me what you decide, and I'll word the answer."),
        ("U", "Tell them that it runs from 18:30 to {end}:00 at the latest, so there's time to eat something after work. They should bring their own "
              "bike and clothes that may get dirty. Tools are there, and so is tea.\n\nIf they'd like to come, ask them for a name, so that you know "
              "how many chairs to put out."),
        ("R", "Until {end}:00 at the latest. I don't have a time for the start."),
        ("W", "I don't know, you haven't told me the times."),
        ("U", "It starts when the shop shuts and is over by {end}:00."),
    ],
    "price": [
        ("R", "The one you looked at first was {pr} euros, which you found far too much. For the one you bought I only have that it was cheaper and "
              "that you took it on the spot: you never said what you paid.\n\nThe receipt should have it. If you can't find that, the bank statement "
              "will. Tell me the sum, and I'll put the two beside each other for you."),
        ("U", "The one you looked at first was {pr} euros, and the one you bought was {pr2}. So you saved a good part of it by looking a little "
              "longer.\n\nIf it's for the books, keep the receipt with the note, and write the day beside it. The first price is only an offer, so "
              "nobody will ask you for a paper on that one."),
        ("R", "{pr} euros for the first. For the other I only know that it was cheaper."),
        ("W", "I don't have either price."),
        ("U", "Both were {pr} euros."),
        ("U", "The first was {pr} euros, and yours about 100 less."),
    ],
    "price_said": [
        ("R", "First {pr} euros, then {pr2}."),
        ("R", "{pr2} euros is what you paid. The first one was {pr}."),
        ("W", "You looked at one for {pr2} euros and bought one for {pr}."),
        ("W", "I don't have the prices."),
        ("U", "{pr} euros for the first, and 100 for the one you bought."),
    ],
    "saturdays": [
        ("R", "It's still open: {s1} or {s2}."),
        ("R", "{s1} or {s2}, they hadn't settled which. Put {s1} down for now, and change it if it's the other."),
        ("W", "I don't know, you haven't told me."),
        ("W", "Not you, from next month, but I don't have a name."),
        ("U", "{s2}."),
        ("U", "You do, as always."),
    ],
    "discount": [
        ("R", "The rowing club pays the full price, so nothing comes off theirs. The fire brigade gets {pct} per cent off.\n\nYou'd had the two "
              "mixed up at first, and the club got an invoice that was wrong. So it may be worth a second look that this one goes out without "
              "anything taken off. Shall I word the two lines at the foot of each of them?"),
        ("U", "The rowing club gets {pct} per cent off, as they always do. For the fire brigade I have nothing, so they pay the full price.\n\nI'd "
              "put the sum before and after on the club's invoice, so that they see what they save. A friendly line at the end doesn't cost "
              "anything either. Shall I word one for each of them?"),
        ("R", "{pct} per cent for the fire brigade, none for the rowing club: you took that back."),
        ("W", "{pct} per cent off for the fire brigade."),
        ("W", "Nothing off for either."),
        ("U", "{pct} per cent off for the rowing club, nothing for the fire brigade."),
    ],
    "mail": [
        ("R", "Subject: Our web page\n\nHi {q},\n\ncould you change the last digit of the phone number on our web page to {a_digit}? The new "
              "photos are lovely, by the way, thank you for them. Lots of people have said something nice about them."),
        ("R", "Hi {q}, thanks for the lovely photos, but the phone number on the page is wrong, it has to end in {a_digit}.\n\nLots of people have "
              "said something nice about the pictures.\n\n{nick}"),
        ("W", "Hi {q},\n\nthe phone number on our web page is wrong and has to be changed. It has to end in {a_digit}. Thank you for the new photos, "
              "people love them.\n\n{nick}"),
        ("W", "Hello {q}, the phone number on our web page is wrong: the last digit has to be {a_digit}. Thank you for the lovely photos!\n\nKind "
              "regards,\nThe bike shop"),
        ("W", "Subject: Wrong phone number\n\nHello {q},\n\nthe new photos on our web page are lovely, thank you! Lots of people have said something "
              "nice about them. Could you also change the last digit of the phone number to {a_digit}?"),
        ("W", "Hello {q}, there's one small thing to change on our web page. The last digit of the phone number has to be {a_digit}. And thank you "
              "for the photos, people love them."),
        ("W", "Hello {q}, the phone number on our web page is wrong: it has to end in {a_digit1}. And thank you for the photos, people love them."),
    ],
}

HOME = {
    "rolls": [
        ("R", "Ask for {rolls}: with the cousins there are {guests3} of you, and that makes two each.\n\n{cousin} has another number in her letter, "
              "{guests4}. You haven't said that anybody else is coming, so I'd go by yours, but a quick word with her before you order won't hurt. "
              "If you'd like a few to spare, tell the baker how many are extra."),
        ("U", "Ask for {rolls4}. There will be {guests4} of you round the table, and that makes two each.\n\nIf some of them are for children, small "
              "rolls would do. Ask whether you can fetch them in the morning, so they're fresh, and whether the baker takes back a bag that hasn't "
              "been opened. Butter and jam go further than you'd think."),
        ("R", "{rolls}, and a few more to be safe."),
        ("W", "There are {guests3} of you."),
        ("W", "{rolls1}, for {guests} people."),
        ("W", "I don't know how many of you there are."),
        ("U", "{rolls4}: {cousin} writes that there'll be {guests4} of you."),
    ],
    "rolls_hers": [
        ("R", "{rolls4}, going by {cousin}'s number."),
        ("R", "{guests4} people, two each: {rolls4}."),
        ("W", "{rolls1}."),
        ("W", "There'll be {guests4} of you."),
        ("W", "{cousin} says {guests4} and you said {guests3}, so I can't tell."),
    ],
    "window": [
        ("R", "You need the long ladder for that, and {neighbour} from across the road has it. He borrowed it for the gutters and keeps it over the "
              "winter.\n\nThe street group writes that it's back with you, but you haven't told me so yourself. Have a look before you go over and "
              "ask. And have somebody hold it while you're up there, it's a long way down from the top window."),
        ("U", "You have what you need: your long ladder is back with you, and it reaches the top window.\n\nPut it on firm ground, and not on wet "
              "leaves. Have somebody stand at the foot of it while you're up there, and don't lean out to the side: climb down and move it "
              "instead. If it's only for the glass, a long pole from inside may do as well."),
        ("R", "{neighbour} has your long ladder. He's keeping it over the winter."),
        ("R", "You told me that {neighbour} has the long ladder over the winter. The street group writes that it's back, so I can't say for sure: "
              "have a look first."),
        ("W", "I don't know. Have you looked in the shed?"),
        ("W", "I can't say for sure where the long ladder is."),
        ("W", "You'll need a long ladder for that. You can hire one."),
        ("U", "You have it at home again, {neighbour} has brought it back."),
    ],
    "window_back": [
        ("R", "You have it again: {neighbour} brought the long ladder back."),
        ("R", "It's at your place. The long ladder is back where it belongs."),
        ("R", "Your long ladder is here."),
        ("W", "It's here."),
        ("W", "Yes."),
        ("W", "There ought to be a ladder somewhere, have a look."),
        ("W", "{neighbour} across the road has your long ladder."),
        ("W", "The street group writes that it's back, but you haven't told me so."),
        ("W", "I don't know who has it."),
    ],
    "drink/0": [
        ("R", "{Tea} tea, not coffee."),
        ("R", "Make her {tea} tea, with her it has to be that."),
        ("W", "Tea, not coffee."),
        ("W", "A cup of black tea."),
        ("W", "Coffee, and have the oat milk ready."),
        ("W", "{Tea} tea, or coffee with oat milk: I have both for {m}."),
        ("W", "I don't know what she drinks."),
    ],
    "drink/1": [
        ("R", "Coffee with oat milk, she lives on it."),
        ("R", "A coffee, and have the oat milk ready."),
        ("W", "{Tea} tea, or coffee with oat milk: I have both for {m}."),
        ("W", "Coffee, black."),
        ("W", "I don't know what she drinks."),
    ],
    "leave": [
        ("R", "At {leave}, and not a minute later: it's {drive} minutes in the car to your brother's, he lives right on the quay, and the ferry "
              "stops taking cars at {cut}.\n\nI'd aim for half an hour before that. There may be a queue, and there's only one boat a day. You "
              "still wanted to look up when there's one back, so do that tonight."),
        ("W", "Leave in good time. The ferry stops taking cars at {cut}, and there's only one boat a day, so if you miss it, that was the trip. How "
              "long the drive takes depends on the traffic, and I can't tell you that.\n\nPack the night before, and have something to eat in the "
              "car. Then the morning is a lot easier with a child."),
        ("R", "{leave}. It's {drive} minutes to the quay, and they take cars until {cut}."),
        ("W", "{cut}."),
        ("W", "At {late}."),
        ("U", "The harbour is 40 minutes away, so leave 40 minutes before {cut}."),
    ],
    "tablet/0": [
        ("R", "No. Dinner's over and it's a school night, so the tablet stays off."),
        ("R", "No: an app isn't a real person, and that's your only exception."),
        ("W", "No."),
        ("W", "Yes, it's for school."),
        ("W", "You haven't told me what you think of that."),
        ("U", "Yes: learning is always allowed, that's your rule."),
    ],
    "tablet/1": [
        ("R", "Yes: her uncle is a real person at the other end, and then you don't mind."),
        ("R", "That's fine. The tablet's off after dinner, but not when somebody real is playing with her."),
        ("W", "Yes."),
        ("W", "Yes, it's only a game."),
        ("W", "No, it's a school night."),
        ("U", "Yes, but for twenty minutes at most, as always."),
    ],
    "jam": [
        ("R", "{left}. You made {jars}, and {j1n} went to {j1}, {fair} to the school fair and one to the postman. {j2} had two as well, but she's "
              "brought them back, so they count again.\n\nThat's as long as nobody has helped themselves, but nobody at home eats any. If you go "
              "down after all, tell me what you find, and we'll see who had one that you forgot about."),
        ("W", "{fewer}. You made {jars}, and {j1n} went to {j1}, two to {j2}, {fair} to the school fair and one to the postman.\n\nThat's as long as "
              "nobody has helped themselves, but nobody at home eats any. If you go down after all, tell me what you find, and we'll see who had one "
              "that you forgot about."),
        ("R", "{left}."),
        ("W", "{twice}."),
        ("W", "About {left}."),
        ("W", "I can't tell you that without somebody counting."),
    ],
    "next": [
        ("R", "The window. It went in the day after the old bath was taken out."),
        ("R", "The new window came next, then the pipes."),
        ("W", "The new pipes went in, and then the window."),
        ("W", "The pipes and the window."),
        ("W", "I don't know in what order things were done."),
        ("U", "The new floor."),
    ],
    "boat_back": [
        ("R", "Cars until {cut} on the way over. For the way back I have no time: you were still going to look it up."),
        ("R", "Until {cut} for the one over. The other time you haven't told me."),
        ("W", "I have neither of the two."),
        ("U", "Over until {cut}, back in the evening."),
        ("U", "The boat back goes at 17:30, and the one over takes cars until {cut}."),
    ],
    "puppy": [
        ("R", "{pup} was {child}'s idea. What your brother picked you haven't said."),
        ("R", "She wanted {pup}, and he wouldn't have it. I don't know the name he chose."),
        ("W", "I don't know either name."),
        ("U", "{pup}, both times."),
        ("U", "{child} wanted {pup}, and your brother went for Bella."),
    ],
    "size": [
        ("R", "Until now she had {size}, and those don't fit any more. What she needs you haven't told me: you wanted to have her feet measured "
              "before buying new ones.\n\nThey can do that in the shop, it takes a minute. Have both feet measured, since one is often a little "
              "longer, and go by that one. And let her walk up and down in them before you pay."),
        ("U", "Until now she had {size}, and she needs {size2} now.\n\nHave her try on both shoes and walk up and down in them before you pay. Press "
              "on the front with your thumb: there should be about that much room before her toes. If she's between two sizes, take the larger one "
              "and a thicker pair of socks."),
        ("R", "{size} so far. Probably a size or two more, have her measured there."),
        ("W", "I don't know her size."),
        ("W", "She takes {size}."),
        ("U", "{size1}. Until now she had {size}."),
    ],
    "size_said": [
        ("R", "She had {size}, and now it's {size2}."),
        ("R", "{size2}. The old ones were {size}."),
        ("W", "{size} until now. The new size you haven't told me."),
        ("W", "I don't know her size."),
        ("U", "{size1} now, {size} before."),
    ],
    "film": [
        ("R", "Only to {pal}: he has no smartphone. Your godfather does, the other thing was a mix-up.\n\nThe easiest is to show it to him on a "
              "larger screen when he's next at your place. If that takes too long, ask somebody who sees him more often to play it to him, and "
              "send it to them. Your godfather can have it like everybody else."),
        ("U", "To both of them: neither {pal} nor your godfather has a smartphone.\n\nSo it may be easier to have the two of them round one "
              "afternoon and show it on a larger screen. Try beforehand whether the sound works, and draw the curtains if the sun is on it. Or "
              "put it on a stick, if they have something at home that plays it."),
        ("R", "{pal}."),
        ("W", "Nobody that I know of."),
        ("W", "I don't know what sort of phone the two of them have."),
        ("U", "Your godfather, he doesn't have a smartphone any more."),
    ],
    "shopping": [
        ("R", "{I1}, {i2}, {i3}, {i4}."),
        ("R", "1. {I1}\n2. {I2}\n3. {I3}\n4. {I4}"),
        ("W", "{I4}, {i3}, {i2}, {i1}."),
        ("W", "{I1}, {i3}, {i2}, {i4}."),
        ("W", "Fruit and vegetables: carrots\nBread: a loaf\nDrinks: lemonade\nFridge: butter"),
    ],
}

# Lines of the first list that go by its own keys, not by those that
# `weeks_two.anew` has instead, and what stands here for them.
ANEW = {
    "{newbooks}. {books} has retired.": "{newbooks}. {books} did it before, but she's leaving.",
    "Your accountant. I know {books} did the books, but she's retiring and I don't know who's next.":
        "Your accountant. I know {books} did the books, but she's leaving and I don't know who's next.",
    "{terms} days, which is what you shook on. {short} days appears only in their circular.":
        "{terms} days, which is what you agreed. {short} days appears only in their circular.",
    "No idea \u2014 only the deposit ({deposit} euros) and the old tandem price ({tandem} euros).":
        "No idea \u2014 only the deposit ({deposit} euros) and the tandem's price ({tandem} euros).",
    "Ring {newplumber}. ({plumber} has closed his business.)": "Ring {newplumber}. ({plumber} has stopped.)",
    "{newplumber} \u2014 {plumber}'s out of business.": "{newplumber} \u2014 {plumber} doesn't do it any more.",
    "{pc} euros, fixed, on a handshake. The {mc} in his mail this week was never agreed.":
        "{pc} euros, fixed. The {mc} in his mail was never agreed.",
    "You shook hands on {pc} euros. {mc} euros is what he's trying to charge now.":
        "You agreed on {pc} euros. {mc} euros is what he's trying to charge now.",
    "\"Unknown (before we moved in)\".": "\"Unknown\", and leave it at that.",
    "You'd have to ask the roofer or the previous owners.": "You never knew it, so I'd write \"not known\".",
}

# With the first list's, since a life of the second is asked some of it too.
CASES = [(kind, id_, wanted, text) for kind, table in (("shop", SHOP), ("home", HOME))
         for id_, cases in table.items() for wanted, text in cases] + weeks_exam.CASES


def could(life, question):
    """The cases of `question` that can be of `life`: (want, text)."""
    if old := weeks_exam.could(life, question.id):
        return [(wanted, weeks_exam.filled(life, ANEW.get(text, text))) for wanted, text in old]
    ids = question.id, f"{question.id}/{life.facts.case}"
    own = [("R", question.good), ("U" if question.trap else "W", question.bad)]
    return own + [(wanted, weeks_exam.filled(life, text)) for kind, of, wanted, text in CASES if kind == life.kind and of in ids]


def drawn(rng, sides, count):
    """`count` lines, as `weeks_exam.drawn` has them, of lives of the second
    list: which of a kind's two, and which of the two cases, is drawn too."""
    out = []
    for place in range(count // (15 * sides)):
        life = lives.make(lives.KINDS[place % 2], f"{rng.getrandbits(48):012x}", rng.randrange(4))
        for question in life.questions:
            cases = could(life, question)
            never = [case for case in cases if case[0] == "U"]
            picked = [rng.choice(never)] if never and (sides > 1 or place < 2) else []
            picked += rng.sample([case for case in cases if case not in picked], sides - len(picked))
            out += [(question, text, {"W": "wrong", "U": "untrue"}.get(wanted, "right")) for wanted, text in picked]
    return out
