# Your security

Hatchling runs an AI agent on your own computer. This page says who does what, in plain words, and what none of them can do. [The scorecard](scorecard.md) and the [known limitations](arch/trust-boundary.md#known-limitations) have the detail.

**In short:**

- With a security key set up, only your key or a backup code opens your vault. Until then, a stolen disk opens it.
- The agent works in locked rooms the operating system's kernel enforces, and uses your API keys without seeing them.
- Windows Setup is unsigned. [Verify its release attestation](windows.md#verify-setup-before-running-it) before running it. Stop if verification fails.
- What it puts in a web address, a search, a page or a coding tool's task is checked for your secrets first, and a run caught with one ends.
- With the web and the browser on, some acts on a site stop for your yes. Many don't, and the wall below says which.
- The biggest limits: malware running as you, a browser that's been taken over, and what isn't sealed on disk.

## Who does what

### You

You decide what the agent may do. Hatchling has no account and no server of its own, so no company holds a copy of your vault's key.

How well your vault is protected depends on what you've set up:

- **With a security key:** the vault opens only with one of your keys or a backup code.
- **With authenticator codes:** you're asked for a code, but what makes the codes is in the keyring on the same disk, so a stolen disk still opens the vault. ([Setting it up](authenticator.md).)
- **Until you set one of those up:** the vault's key is in a file on the same disk. Hatchling restarts by itself, and a stolen disk opens the vault. Protect your vault changes that.

### The Keeper

The Keeper guards your secrets: your API keys and saved sign-ins. It's a separate program, running as its own user where Windows Setup or the installer set Hatchling up; run by hand, not as root, the Keeper and the Broker run as you, and `sudo hatchling-broker doctor` says so. Secrets are sealed on disk. Each secret it hands over and each check of a text goes in a log. Past 64 alike in an hour, the rest share one line that counts them. To read it, run `sudo hatchling-broker vault-audit log`, or on Windows, `wsl -d hatchling-wsl -u root -- hatchling-broker vault-audit log`. Listing, adding or deleting a saved sign-in isn't logged there.

No cell can ask the vault for a secret and read it, whatever it's been granted. The agent can use a key without seeing it: at most its cell holds a stand-in, and the real key is put in at the boundary, after the request has left the cell.

There's one exception: the browser's cell. A saved sign-in's username and password enter it at the moment it fills a login, because something has to type them. A kept session's cookies enter it when it starts. That isn't because the browser is trusted, and it extends to no other cell.

### The Broker

The Broker is the watchman. An agent's cell has one line out, to the Broker, which checks each request against what's been granted. No cell asks the Keeper for anything: a browser's sign-ins are typed in for it by the Keeper.

After a chat or scheduled run, the Broker writes which tools it used and how each ended, and Activity shows that as the run's trail. You can compare what the agent said it did with what it did. The line under each answer also says what the run did outside itself: how many files it wrote in its computer, how many commands it ran there and how many failed, and what it gave you. Those are the Broker's own counts, so an answer that claims 30 files can be read against a line that says 29. A file that a command wrote isn't counted as a file: the command is. The trail names tools, never what they carried. Two things are named: a file you hand the agent is a line of its own, with the name its inbox gave it, its size and how it ended, never what it held or your name for it; and so is a file the agent gives you, by the plain name Hatchling gave it, its size and how it ended, never what it held or where it was. A subagent's own tools aren't in it, though what it did outside itself is counted in its parent's line, and the trail is written as a run ends, so a crash of the Broker can lose it.

### The cells

The agent works in cells, locked rooms the operating system's kernel enforces. A tricked or broken agent can't get out of its cell: the kernel stops it, not a request to behave. Each cell is made with the kernel's namespaces and held to a syscall filter; on a kernel without either, no cell starts, and `doctor` says which is missing.

Where this machine gives Hatchling a cgroup, each cell's memory and CPU are bounded as a whole, and a cell that ends is killed as one. Held by process limits alone, they aren't, and the agent's computer and its browser can't run; this page says so on such an install, and so does `doctor`.

An agent's cell has no network, and none of your files or vault secrets are in it. What it knows, the Broker hands it: your conversation, what it remembers about you, and your goals. That goes when the cell ends.

Where the installer or Windows Setup installed its image, on x86_64, the agent also has a computer of its own, the Room, for a chat to use: a cell like the others, with no network and a user of its own, running a verified read-only image under its own syscall filter. Unlike a cell, it keeps the agent's files between commands and chats, on a disk of its own that your vault's key encrypts: with that key in a file, or behind authenticator codes, a stolen disk opens it too. `doctor` says whether the Room can start on this install, and what's missing if it can't. Locking the vault closes that disk, and resetting the agent or everything wipes it. Resetting the conversation clears the main chat and every side chat, and keeps that disk.

Two kinds of cell, both off until you set them up, reach further: a browser's reaches only sites you've approved, and a coding tool's reaches only its own vendor's API. No chat or scheduled run can start a coding tool yet.

On Windows, the setup's distro doesn't mount your drives or start Windows programs, so an account in it that isn't root can't reach your files through your drives or a Windows program. `doctor` checks that this still holds.

### The wall

Reading the web and the browser are off until you set them up. Once they're on, these stop for your yes:

- A site the agent hasn't been allowed. In a chat, it waits for you. A scheduled run doesn't wait: unless you say yes while it's still running, it goes on without the page. Its card says whether the agent had read anything from outside before it asked, such as a web page, a search or a file you sent, because what it read could be steering the request. So does the card for browsing signed in as you.
- On a site you kept a sign-in for: pressing Enter, clicking anything but a real link, and choosing an option. If you keep it while the agent's browser is open, this starts the next time the agent opens a page, not when it follows a link. If you sign in under Take control and don't keep it, the agent isn't stopped there.

Building an idea into an artifact stops for your yes too, once a builder is set up. So does saving something to the agent's memory about you, unless you've given it `user:write` yourself, or **Keep what you tell it automatically** is on, as it is until you turn it off. Then what it learns in a chat that read nothing from outside can be kept without asking, at most 20 a day.

You can also say no to a site for good, with **Block for good**: under Review scope on its card, or in Permissions on the row of a site you allowed or signed in to. The agent can't open it, or any name under it, in any task, and it can't ask you again until you unblock it in Permissions, under Websites. It's blocked in the agent's browser under Take control too. A kept sign-in stays; delete it under Signed-in sites. A block doesn't stop a search result from quoting the site or another site from having the same words, and it doesn't hold for services Hatchling itself is set up to use, such as your model's.

These don't stop: a command in the agent's own computer, or reading, searching, writing or editing its files there. Nothing in it reaches your machine or the network, and each one shows in Activity.

A script on a schedule stops for your yes, once. The agent can write a Python script with you in a chat and ask to have it run at a time you choose. The card shows the script whole, and what you approve is that text: Hatchling keeps its own copy, and runs that one even if the agent changes its file later. A script that Python would read as something else than it shows, by hidden characters, another encoding or letters dressed as others, never gets to you. A letter that may only look like a plain one has a box around it on the card. If a script of the same file is on your schedule already, the card says so, and your yes replaces it. It runs by itself, with nobody there and no AI reading along, in the agent's computer with nothing else running, for two minutes at most. It has no internet and none of your passwords or keys, and what it prints is posted in your chat. If you can't read Python, you go by what the agent told you it does. Schedules shows the script again, how its last run went, and **Remove**, which also ends one that's running. After you restore a backup, every script waits for you to start it again.

These don't stop, on a site it's allowed: typing, scrolling, reading a page, following a link, and arrow keys, which can change a list or a radio button. On a site with no kept sign-in, pressing Enter, clicking and choosing don't stop either.

Some text on its way out is checked without asking you. What the agent puts in a web address, a search, text typed into a page, or a coding tool's task goes past the Keeper first, and so does what a coding tool hands back. If it holds a secret Hatchling keeps, it isn't sent, the run ends, its agents and any coding tool they started are killed at once, a browser closes with its session, and you're told once in the chat. You're told what kind of thing was stopped, never which secret. The schedule, hook or follow-up that started the run, and any follow-up the run asked for that hasn't run yet, don't run until you look: in the app under Needs you in Scheduled work, or, for a hook, which the app doesn't list, until you resolve it through the API.

The agent's replies to a channel, such as a chat app you connected, are checked for your secrets and for private keys before they go, unless the operator turned that check off; `doctor` says when it is.

## What it can't do

**Malware running as you.** On Windows, any program running as you can run `wsl -u root` with no password, so it can reach the Keeper's memory while the vault is unlocked, and change Hatchling's programs to catch your next unlock. Hatchling doesn't protect against that. On any install, a program running as you can also open the app as you and say yes to what it asks.

**Other people on the machine.** The app listens on this computer only, and anyone who can read its address, which holds its token, can open it. When the app starts, it prints that address only to a terminal, so the system's log doesn't hold it.

**Losing every way in.** With a security key, if you lose every key and every backup code, nobody can open the vault. Register a second key, and keep your codes somewhere safe.

**A fooled agent.** A page can steer the agent. What stands in the way is the wall above, so what doesn't stop there can still happen. A link that changes something changes it. A click on a real link lands where the page says, so a page can lay something else over it, and its script can act on the click. What the agent knows, such as your memory and your conversation, can leave in an address or typed text to any site it's allowed. The check above looks only for your secrets.

**A compromised browser.** The browser's own sandbox is off, because its cell does that job, so one bug in how it draws a page can take the browser over. A browser that's been taken over can claim to be on any site kept for its own profile, and be given that sign-in when the agent calls for it. It already holds that profile's session cookies. The damage stays inside that profile and the sites you approved. A script on the page can also move the focus while a login is filled, so a password can land in another field. Passwords and cookies are hidden from what the agent reads only by exact match, so a page that changes one first can show it to the agent. Up to three characters of one can show where a page's text was cut short. What you type under Take control isn't hidden at all.

**A compromised Broker.** The wall is the Broker's own, so taken over, it can ignore it. It can reach any https site through the web and the browser, with a profile's cookies, and ask for a sign-in to be filled on a page it serves. It holds the keys to everything but the vault and the sign-ins, including your conversation and kept cookies, and it can get your channel accounts' credentials and any secret a cell stored, each read logged. It can't get the vault's master key, or your API, search or coding tool keys. Where the kernel has Landlock, the Broker's own files are confined to what it needs; on a kernel without it, a compromised Broker reaches every file its user can, and `doctor` says so.

**The kernel, and hands on the machine.** A bug in the operating system's kernel can get out of every cell. Hatchling doesn't try to stand up to someone who has the machine itself while the vault is unlocked, and it stays unlocked until you lock it or it restarts.

**What a hosted model sees.** If you choose a hosted model, what you say and what the agent reads goes to that company, and through OpenRouter also to the company that runs the model. So do your memories, and the recent messages you sent to that company, when Hatchling tidies its memory after you've stopped chatting. Messages you sent elsewhere, to a model on your own machine included, aren't, unless you say so on the Memory page. If you switch to another company's model, it gets the conversation so far. OpenRouter is also told the calls come from Hatchling, by two headers that are the same for every install, and which calls belong to one run, by a name that's random for each run ([Using a hosted model](hosted-models.md)). A model on your own machine keeps it here. Whichever model you use, a search goes to the search provider, and what a coding tool is given goes to its vendor.

**What other accounts on the machine see.** A program's command line can be read by every account on the same machine. Hatchling never puts what you write to your agent in the app on one. Three things are on one, while they run, and the first two can repeat your words: a coding tool's task, because that's how Hatchling gives it to them, the commands and searches your agent runs in its own computer, and a task you type into `hatchling-broker schedule add` yourself.

**What isn't sealed.** Memory items, goals and what you tracked are sealed where they live. The agent's session records and context log, feed posts, decisions, ideas, the file a run starts from (what you asked and the conversation it's given, removed as it starts), coding tools' temporary files, the usage and activity logs, your secrets' names and the Keeper's log aren't, on any install. Anyone who can read the disk can read them. A backup of them is sealed, and opens with what opens your vault: with authenticator codes, that's inside the backup. Your decisions are kept at all only where the scheduler is set up; `doctor` says when they aren't.

**What a disk can keep.** Protecting your vault overwrites the old key file before removing it, but a disk can keep older copies of its own, and old sealed files aren't overwritten. That goes for the agent's room disk too, where there is one: changing the vault's key changes its lock, not the key inside it, so an older copy of its lock still opens it with the old key. Memory in use can reach the swap file, and Hatchling doesn't lock it.

**What the secret check misses.** It looks for a secret as it's held and in common encodings. A secret under 8 bytes counts only when it's the whole text, one that's been changed or split up first isn't found, and cookies aren't checked. What's sent to your model and to APIs you've granted isn't checked. Wrong guesses aren't limited, but all are in the log, and a right one is told from them. A follow-up that starts before Hatchling has held it goes on. If the Broker restarts in the moment between the stop and the hold, one not held yet runs when it's due. A service that echoes a credential back in another encoding can show it to the cell.

**Your typing under Take control.** What you type goes through the app to the site, and so does a one-time code a site asks you for. Your keys, PIN and saved passwords don't go through the app.

**What the trail doesn't say.** It shows which tools a run used, not what it passed them. What each run's model was sent, and what it answered, is kept apart from it, sealed, for 7 days or 200 runs, whichever is less. `HATCHLING_TRACE=off` keeps none ([What the model saw](model-trace.md)).

**A file you hand the agent.** It goes into the agent's own computer, which reads it and can change none of it, and nothing in it is ever run for you. Still, the agent reads it as it reads a page: a file someone sent you can steer it like a page can. If it holds a secret your vault keeps, Hatchling puts it all the same and says so, as it's your file; with a hosted model, what the agent reads of it goes to that company. The agent isn't told of that one until you allow it, but it's in the agent's computer, where the agent could find it.

**A script on a schedule.** Your yes is for the script's text, not for the files it reads. It reads the files in the agent's computer as they are that day, the agent can change those, and a script can run code it finds in them. It can also change and delete the files there. What it prints reaches you and no AI, but it can be wrong, or say what a file it read told it to: don't follow it as you'd follow Hatchling's own words.

**A file the agent gives you.** It's a copy of a file in the agent's own computer, checked for the secrets Hatchling keeps, file and name, before it's kept for you. The check catches accidents, not a determined agent: a secret encoded, compressed, encrypted or split up isn't found, and the real control is that Hatchling never puts your vault's secrets in its computer, though a file you hand it can hold one, and so can what you type in the chat. One file can test many guesses at a secret at once, so one found turns giving files off for that conversation: the agent can't try again. Every file checked counts as one of the conversation's 16, kept or not, and one the Library has no room for is refused before it's checked, so a conversation makes at most 16 checks. Every byte read out of the agent's computer counts toward the conversation's 128 MiB, kept or not, and a restart gives none of it back: only your new conversation does. A folder the agent gives you is one of the 16: every file in it is read and checked, with every name in it, as one, and a secret anywhere in it withholds all of it. Links, other drives and special files in it are left out and counted, never followed; a name your computer can't hold, or Windows would act on, refuses the whole folder. A secret shorter than 8 characters, a short password say, can be missed in a folder: it's looked for only as all of a file, and in a folder it's checked among the other files. A folder is read file by file, so one the agent changes while it's read can come back part old, part new. A file the agent made can be hostile to whatever opens it: Hatchling gives you it to download, as a file, and never opens or runs it for you. For a text file or source code up to 1 MB, the app shows you its start when you press **Look inside**, and never before: it reads all of the file, checks it against its hash, and shows at most 40 lines or 4,000 characters of it as plain text, in a box that says it's the agent's. A web page or a drawing is shown as its source and never drawn, and hidden characters are shown by their codes. What it says is still the agent's word, so don't follow it as you'd follow Hatchling's. The app says when a file is a program, a document with macros or a page that can run script, but a file of any kind can attack the program that opens it. Hatchling won't give you a file that Windows acts on when you only open its folder (a shortcut, `desktop.ini` and the like, which can make Windows connect to another computer with your sign-in); one inside an archive acts when you unpack it. Windows marks a file saved from the app as from the internet, as it does any download, so it warns before running one; that was seen with a Chromium-based browser. A folder, a reply's files, any you choose, or **Download all** save as one `.zip`: each file checked against its hash first, a folder's files under its name with its folders as they were, and every path checked again by the app as Hatchling keeps them, so nothing in it unpacks outside the folder you unpack it into, and nothing in it is a link. Empty folders, and which files could run as programs in the agent's computer, don't come back. A folder can hold a git repository, in a `.git` or bare, and git run in it can run that repository's hooks and settings: the app says when it sees one. A `.zip` the browser marked keeps the mark on each file Windows' own Explorer unpacks from it; some other unzip tools, PowerShell's `Expand-Archive` among them, don't keep it. The audit trail says that a file was downloaded or removed, not which one.

Found something that isn't here? [Report it privately](../SECURITY.md).
