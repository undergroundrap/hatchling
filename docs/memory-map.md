# Reading your memory map

Your Memory page opens with a map of your memory ([WO-062](workorders/workorder-062-memory-map.md)): how much is kept, where it came from, and how much of it the agent can be shown at once.

## What it shows

- **One sentence on its health.** How much of your memory the agent can be shown at once, as a share ("about a third"), and how many memories have never been used or not in 90 days.
- **A bar by where memories came from:** your chat, other chats, scheduled runs, the memory loop, ones you approved, ones you wrote in your MEMORY file. Each part is named beside the bar, with its count.
- **A row per place memory is kept:** yours, and the agent's own notes about work on this machine. Each row has its count, its size, when one was last used, and when one last changed.
- **Your MEMORY file against its limits:** its size of 48 KB, and its memories of 500.

## What "used" means

A memory is used when Hatchling gives it to a run: in the short index every run gets, whole, or because the agent searched for it or read it.

Hatchling itself records each time. It's kept sealed beside your memory, and the agent is never shown it. The count only grows when Hatchling actually gave the memory to a run, never because the agent said it used it. A search from a separate chat that you let read what the shared chats remember isn't counted: that chat only reads.

## What to do with it

The agent is given a bounded amount of memory each run: up to 5 KB of memories whole and up to 3 KB of a list of others, each with a short label, chosen by what the run is about. The agent can search for the rest.

When a memory's file is damaged, runs and searches go on with the others and are told how many are left out. The Memory page can't show its list then, and what the agent wants to remember waits for you. Restoring a backup from before the damage brings the memory back.

So a large memory doesn't fill the agent's context, but it can crowd a relevant memory out of what a run is shown. When the map says the agent can see only a small share, or many memories go unused, it's worth tidying:

- Forget what's no longer true from the list below the map.
- Turn on **Tidy memory in the background**, so the memory loop merges duplicates and asks about what may be out of date.
- Keep long lists and documents as notes in the Library, not as memories.

Hatchling never forgets a memory on its own: forgetting is always your click.

## When a night came to nothing

An hour after you last chat, the memory loop tidies your memory. When that comes to nothing, the page says so on a line of its own: when it was, why in a few words, and when it's tried again. What the last night that worked did stays above it, and the line goes once a night has worked. **Tidy now** ends the same way, and how it ended is read out by a screen reader.

After three nights that came to nothing, with none that worked between them, Hatchling tells you once in the main chat, and not again until a night has worked. If one works before you open the app, you aren't told. Tries less than 20 hours apart count as one night. What isn't counted: a night stopped because you began to chat or paused Hatchling, one cut off as Hatchling itself was stopped, and one your model's provider turned away for its key or a used-up limit, as Hatchling tells you of those by themselves.

What's kept of it is when it was, one of a fixed list of reasons, and how many nights it's been: none of what was read or written.

## What a night left out

Each night the memory loop says of each message of yours what it made of it. A long one, or three or more sent in one go, may be pasted text, and it can't tell: so it isn't read as your own words, though you may have typed it all, and the page says how many there were. Under **Tidy memory in the background**, **What it left out** lists the newest 40 it kept nothing of though there was something in them, each with its day and why: it mattered only that day, it would have been a guess, the words weren't yours, or it was passed over twice. **Show what you said** opens the message, as long as it's still kept. The list itself holds none of your words.

**A memory that looks turned waits for you.** The loop writes most memories in words of its own, and one small word decides what they say: "Don't pay the old account any more" isn't "They pay the old account". So Hatchling counts the words that say no, as "not", "never" or "stopped", in each memory, and in each correction, and in the sentences of yours it quotes from. When one says no more often than the other, it waits on this page. The card says that it may say the opposite of what you said. A reason the loop gives is counted too, when it's about the same. That's a count, for English. It doesn't see every way of saying no, and it asks about quite a few memories that are right.

**What you ask to be remembered in so many words** ("My flour supplier is called Miller & Sons, please remember that") is kept at once, in your exact words, also in a chat that read a file or a page. There, anything else the agent would remember waits on this page, but for a lasting wish. Yours waits too when it has a day or a date in it, goes against guidance you approved, replaces something kept, or came in a longer or pasted message, when you send another message, and when anything stands beside it but thanks, a greeting, a plain request or another such ask. It works with "remember that", "remember:", "remember I'm …", "remember my … is …", "don't forget that", "keep in mind that" and "make a note that", and after it with "please remember" or "remember that", in English.

**A lasting wish** ("From now on write prices as 40 euros") is kept in your exact words, and Hatchling says so in the chat with **Forget**. It waits on this page for you instead when it may be only for a time ("until Friday", "for now"), isn't in English, or when something you said just before it or later may change it. In the list it says when you said it. One that a memory says already isn't kept again: the nightly run counts it as remembered already, and what waited here for the same goes. Two wishes that may not go together both stay, and the notice names the other one. Only what you say in the main chat is read for one, not in a side chat.

## What isn't on this page

When the agent asks to schedule something and you answer the card, the chat it asked in keeps a note of what came of it for the agent's next answers there, so it doesn't ask you again for what you declined. That's no memory, so it isn't counted here: it's kept for a week at most, "New conversation" ends it, and what you forget here goes from it too, when it says it.

## The tidy card

Once your memory holds more than three times what a run is shown, the memory loop puts a card on this page after its run: **Memories you might not need**. It lists up to 20, each with why:

- **A duplicate of another memory:** one the loop found but had no room to merge. The memory it would be merged into is never on the card, so forgetting every one on it can't lose the fact.
- **Due to be checked again:** past the day it said to check it by.
- **Not used in 90 days**, or last used on a day that long ago, by Hatchling's own record. A memory that record has never seen given counts from when it was kept, or from when Hatchling began keeping the record, whichever is later: after an update, nothing is called unused for 90 days.

Tick the ones to forget and choose **Forget the ticked ones**; you're asked once more. **Keep them all** keeps every one. Either way, the card is decided: what you kept isn't proposed again (Hatchling remembers your latest 256), and only one card waits at a time. While your choice is on its way, the card waits for it, so a second click can't send another.

A memory that changed, or was already forgotten, after the card was made isn't forgotten: the card says so beside it.
