# Trust Boundary

This document describes what hatchling trusts, what it doesn't,
and where the lines are drawn. If you're new here, read this
first — it explains why the architecture looks the way it does.

## The principle

**Nothing inside a cell is trusted. Everything the owner can see
is transparent.**

Hatchling runs untrusted workloads (agent skills, external CLI
tools, generated code) in isolated cells. The cell is the unit of
distrust: code inside a cell is assumed hostile until proven
otherwise, and the isolation mechanisms don't depend on the
code behaving well.

The x86_64 room syscall profile under WO-034 permits Unix sockets and
socketpairs and refuses other families, `bind`, `listen` and `setsockopt`. Refusing
socket options prevents credential options from assigning an address to a
Unix datagram socket without `bind`. The profile returns `ENOSYS` for
`memfd_create` to prevent that route around writable mounts' `noexec` flags.
The installed launcher applies the profile before executing the Room
supervisor. Its kernel fixture also checks the profile at that exec boundary.

The Room's image is its own programs: the GNU file tools, a shell, Git,
Python and its libraries, Node, and a few more. At everyday work they ask
the kernel for calls the CLI profile doesn't have, and a call outside a
profile ends the process. The Room's profile decides each of them, in the
Room alone, and the source says of each what it can and can't do and
which program asked.

Twenty-one are allowed. Fourteen are an operation the profile already
allows, asked another way (`fchdir` for `chdir`, `creat` for `open`,
`fstatfs` for `statfs`, `symlinkat` for `symlink`, `dup3` for `dup2`,
`openat2` for `openat`, `llistxattr` and `flistxattr` for `listxattr`,
`sendfile` for `copy_file_range`, `fchownat` for `fchown`, `fchmodat2`
for `fchmodat`, `inotify_init` for `inotify_init1`, `waitid` for `wait4`,
which the Room's supervisor asks when its search program can't start),
or a hint that changes nothing (`fadvise64`). Seven are small things of a process's own: waiting for a
signal (`rt_sigsuspend`), a timer that signals the process that made it
(`timer_create`, `timer_settime`, `timer_delete`), reading how a process
is scheduled or what capabilities it has (`getpriority`, `capget`), and
asking to be scheduled after others (`setpriority`). That last reaches
every process of the Room's user, the supervisor among them, and can only
lower: a job can make the supervisor wait its turn, as it could by keeping
the processor busy.

Eleven are not granted, and are answered with an error instead of ending
the process:

- `fsetxattr`, `fgetxattr`, `getxattr` and `lgetxattr`, `ENOTSUP`: no
  call that sets an extended attribute or reads one's value is allowed.
  `install`, `sed -i` and `ls -l` ask, and go on as on a file system that
  has none.
- `link` and `linkat`, `EPERM`: there are no hard links in the Room. Git
  asks for one as it stores an object and renames the file when it can't;
  `ln` says it isn't permitted.
- `sync`, `ENOSYS`: it writes out every file system on the kernel, which
  isn't the Room's alone. `fsync` of a job's own file is allowed.
- `mknodat`, `EPERM`: no device files or named pipes are made. `make -j`
  goes on with a pipe that has no name.
- `setfsuid` and `setfsgid`, `EPERM`: no process changes who it is to the
  kernel. The terminal library asks for the user it is already, before it
  reads a terminal's description, and takes no notice of the answer.
  `pytest`, `tput` and whatever loads Python's `readline` ask through it.
- `io_uring_setup`, `ENOSYS`: `io_uring` asks the kernel for work through
  a queue the filter can't see into, so there is none. Node goes on
  without.

Those answers follow one rule. A call an ordinary program makes in
ordinary use, and that isn't granted, is answered with an error the
program already handles: it goes on without, or says plainly what it was
refused. Every other call outside the profile still kills the process,
and that kill is kept as a signal: a job that dies of it asked for
something no ordinary program asks. A call is answered this way only once
a program was seen making it and seen handling the answer. The calls
beside these (setting or removing an attribute another way, reading one
by name, the rest of `io_uring`) still kill.

What is decided is what the image's programs were seen to ask, run in the
image under the profile: 127 commands, in
`scripts/room-image-tools-proof.sh`, which the release's checks run on
the image they build. One allowed call is ahead of the image: `openat2`,
which a newer `tar` than the image's asks for as it unpacks. Python's process pools don't work in the Room: they
need `/dev/shm`, and the Room has none. That is the Room's mounts and not
its profile.

The room image admission helper takes the expected verity root and image SHA-256
from a trusted caller. It pins both installer-owned regular files, verifies
the image's exact SHA-256 and verity root, and activates dm-verity with the
same descriptors. The kernel continues checking reads through the read-only
mapper. The spawner must keep it until the room exits and confirm removal.
Failed startup returns a handle for cleanup only. It waits for any active
verity helper to exit before confirming absence or retrying removal.

The separate WO-034 room mount plan requires a single-threaded PID 1,
makes its mount namespace private, and uses the verified system image
as the executable, read-only root. Other tasks must not exist before the
root switch: a sibling could retain the previous root through `/proc`.
The verified entry pins the mapper in that namespace and checks that the
detached SquashFS mount belongs to its device before attaching it.
The handoff entry receives an `O_PATH` block descriptor and its expected
device number on the spawner's private launch socket. It checks both
before mounting, closes the socket before entering the room, and
checks the detached SquashFS against the same device. The spawner
retains the mapper and owns its cleanup after the child exits.
The spawner has a private mount-admission request for an open room.
The request carries no image path or digests. The spawner requires a
root-controlled `/etc/hatchling/room-image.admission` record with two lines,
the expected verity root and then the image SHA-256, from independently
attested release data. It pins the image under
`/usr/local/share/hatchling/room` and refuses admission if either input
fails verification. The trusted helper receives the private socket as
stdin and takes it out of stdio. The spawner requires a pidfd for the
namespace helper before sending the volume and mapper. The launcher joins
its own required cgroup before its first exec, so the namespace helper
inherits the limits. The helper starts in namespaces of its own: PID,
network (loopback alone), IPC, mount, UTS and cgroup. The last two keep
the machine's name and the host's cgroup paths from the Room: it is
named `hatchling-room`, and its cgroup is the root of what it sees. The group allows 512 tasks, no swap, memory up to
the smaller of 4 GiB and one quarter of physical memory, and CPU time
equal to half the cores available to the spawner. Admission fails if the
group cannot be configured or joined. The spawner confirms helper exit
and drains the whole group before closing the mapper. If cleanup is incomplete,
the spawner retains the handle and retries before closing or wiping the
disk. Windows Setup supplies the record and image after the owner verifies
the exact Setup executable through GitHub's independent attestation route.
WSL checks the bundled files against Setup's embedded manifest and publishes
the record last. Linux installation from a separate release directory
requires its own manifest attestation path.
The encrypted-volume entry pins the expected ext4 root, then resolves the
fixed workspace, inbox and skills siblings on that same mount. Root controls
the volume root, the inbox and the skills folder. A symlink or nested mount
cannot supply any of them.
It mounts the encrypted workspace and 512 MiB session scratch with
`nodev,nosuid,noexec`, and attaches the spawner's inbox read-only at
`/workspace/inbox` and its copy of the skills the owner enabled read-only at
`/workspace/skills` (WO-046), both `noexec`. Installed admission grants the dedicated Room group
write access to the authenticated workspace root. Root owns that directory
and its inbox and skills attachments. A `skills` the Room made in its
workspace before its skills were attached is moved aside, as
`skills.moved-<n>`, the first time the disk opens, never removed. The workspace's sticky bit protects the attachment
while the Room creates and manages its own files. Existing root-private
workspaces receive the grant without changing their contents. It refuses
links in mount targets, leaves source
submounts behind, and exposes a read-only PID-only `/proc` and just
`null`, `zero`, and `urandom` under `/dev`. After the root switch, the
trusted PID 1 forks the image supervisor as PID 2. The supervisor runs
as the dedicated `hatchling-room` account with empty supplementary groups,
no new privileges, null stdio, and an empty environment. Only its own
socket crosses exec.

The supervisor's readiness frame, at most 256 bytes, is `ready` and the name
of each request it knows. The spawner asks it nothing else: a caller whose
request it didn't name hears that the Room image is older than the broker,
and the session goes on. An image from before readiness named requests says
only `ready`, and one that then closes when asked something is said to be
older than the broker, not just closed (WO-071). The names tell the spawner
only what not to ask: a supervisor that names what it can't do is asked it,
fails, and ends its session, as it would anyway.

After readiness, the private spawner channel asks the
supervisor one thing at a time, in typed frames whose unknown fields never
decode: to start a job, to stop one, to hand over a kept piece of what
an ended job wrote, to hand back a page of a file, to search its
files, or to write a file or edit one. Each answer must
echo its ask's nonce. The one thing the supervisor says unasked is that a
job it was given has ended.

A command is a job, named by whoever asks for it. It is a program named
plainly (found on the fixed path `/usr/local/bin:/usr/bin:/bin`, all of it
in the read-only image) or by its absolute Room path, with direct argv and no shell, a working directory (`/workspace`
unless one is named), and up to 32 KiB on its standard input. A job gets a
fixed environment (`PATH`, `HOME=/session/home`, `TMPDIR=/session`,
`LANG=C.UTF-8`) and a process group of its own. Its home goes with the
session, so nothing a job leaves there is read by a later session's jobs.
At most four jobs run at once, for every run together. One asked for when
all four places are taken waits in line, first come first served, for as
long as its asker said it would wait, at most a minute for an agent
session, and has a place when its turn comes. Its time limit counts from
then, not from when its program starts. One that gets no place in that
time never starts, and neither does one asked for when 16 already wait:
the answer says how many run at once and how many of them are the asker's
own run's, and nothing more of the others. Whose a job is comes from its
name, which the broker gives it.

A job is over when its first process ends. Whatever that process left in
its process group is killed with it, and a pipe held open outside the
group is read for a fifth of a second more, no longer. The supervisor
keeps the first and the last 16 KiB of each output stream, with the count
of the bytes between them, and writes the whole of each stream, up to
8 MiB, to a file in `/session/jobs`. A session directory that is full
still runs a job: its files are then short, and said to be.

A page is some of a file's lines: from a line the asker names, counted
from 1, as many whole lines as were asked for (never more than 2000) and
as fit in 8 KiB. The supervisor reads the file itself, as the Room's user:
no job is started, and none of the ended jobs it remembers is forgotten
for it. It opens the file without waiting and reads only a file, so a
pipe or a device can't hold it; it looks no further than the first 32 MiB
for the lines; a first line longer than a page comes back cut, and said
to be; and lines with a byte no text has aren't handed back. The path is
absolute and at most 1024 bytes. Nothing in the spawner or the broker
reads the file's bytes: they are carried as they came. A page is not
kept: asking again reads the file again.

A search is for the lines that match a pattern, in a file or in the
files under a directory. The supervisor starts the Room's own search
program (`/usr/bin/rg`, in the read-only image) for it, as the Room's
user, under the Room's filter like every process there. It is no job:
it has no name, nothing it writes is kept, and none of the ended jobs
the supervisor remembers is forgotten for it. Three words are the
asker's: the pattern (one line, at most 1024 bytes; an expression, or
the very words to find), the path (absolute, at most 1024 bytes), and
perhaps a glob that the names of the files looked in must match (one
line, at most 256 bytes). Each goes to the program as the value of an
option written with `=`, or after `--`, so none can be read as an
option, whatever it begins with; every other argument is fixed by the
supervisor, and no shell is in between. The program reads no settings
file, follows no link, passes over a repository's own records (`.git`),
files over 8 MiB and files that aren't text, and looks in every other
file, hidden or not. It starts with the fixed environment a job has,
less a home, and standard input and error that go nowhere.

A search is short on purpose. The supervisor reads what the program
prints for five seconds and for 8 KiB, whichever comes first, then
kills the program's process group and waits for it: the one thread
there is waits with the search, and a job goes on running meanwhile.
What is handed back is whole lines, each `path:line:text` with at most
400 bytes of a long line, and whether the search was stopped before it
had looked everywhere. A path with nothing at it is said before any
program is started. A search is not kept: asking again looks again.

The spawner may ask the supervisor to change a file: to write it whole
(a path, absolute and at most 1024 bytes; at most 32 KiB; and whether
a file already there is to be replaced), or to replace one exact piece
of its text (the text to find, 1 to 8 KiB; what to put in its place, at
most 8 KiB; and whether every place the text is at is meant, or the one
place it must then be at). The supervisor does it itself, as the Room's
user, under the Room's filter: no job is started, and no program is
run. It adds nothing to what a job could already do to the same files.

A file is never changed where it lies. What it is to hold is written
beside it, under a name of the supervisor's own, and given the file's
name in one step, so nothing that reads the file sees half of it and a
write that fails leaves the file as it was. A new file is given its
name only if nothing has that name, by a rename that replaces nothing:
there are no hard links in the Room. The directories a new file is
under are made if they aren't there. A file that is replaced or edited
keeps its mode. Only a file is written over or edited: a directory, a
link, or anything else at the path is left alone and said, and a link
is never followed to what it names.

An edit is exact. The file must be UTF-8 text of at most 4 MiB, before
the edit and after it, and the text to find must be in it byte for
byte. Text that isn't there changes nothing. Text that is there more
than once changes nothing either, unless every place was asked for: how
many places there are is said, and the lines the first eight start on.

A change that got no answer is never asked again. When a session ends
with a change the supervisor was given and hadn't answered, whoever
asked is told the file may or may not have been changed; a change the
supervisor was never given wasn't made, and is said as that. No file is
changed for a caller that has gone.

The spawner may ask the supervisor for a file in the workspace whole,
for it to be handed to the owner (WO-041): a path under `/workspace`,
absolute and at most 1024 bytes. The supervisor reads it itself, as the
Room's user, under the Room's filter, a piece of at most 32 KiB at a
time, each asked for on its own from where the last one ended: no job is
started, no program is run, and nothing is kept between pieces. It opens
the workspace, then the file beneath it with `openat2`: no step of the
path may be a link, lead out of the workspace, or cross onto another
file system, the inbox's mount among them. It opens without waiting,
and reads only a file, so a pipe nobody writes to can't hold its one
thread. Each piece says the file's length, its inode and when it last
changed, as they were before the piece was read; a file that changed
while a piece was read is said to have, and no piece of it is handed
back. This is honesty and liveness, not secrecy: the Room's user can
copy anything it can read into the workspace and hand that over.

The spawner puts the pieces together, as root. It hands the file back
only if the inode, length and change time the supervisor said of it are
the same from its first piece to its last, if it is no longer than
8 MiB, which is known from the first piece before any more is read, and
if it was read within two minutes, the Room's start among them: a
supervisor that answers each piece just in time can't hold a caller for
the length of every piece's own wait. A file that changed, is past the
bound, or took too long isn't handed back, and is said as that. The
broker reads it from the spawner only at the length the spawner said,
and never past the bound.

What is compared is what the supervisor says, and the supervisor is the
Room's: a file can change in ways its change time doesn't show (a write
through a shared mapping is seen only when it is written back), and a
file put together from pieces may then be one that never was whole in
the Room. That is the Room's own file, as the Room's user could have
made it. What matters is after: the broker hashes, checks and keeps the
one copy it was handed, and never reads the Room again for it.

The spawner may also ask the supervisor what one folder in the
workspace holds, for a folder to be handed to the owner (WO-043): the
workspace itself, or a path under it of at most 1024 bytes, none of its
steps empty, `.` or `..`. The supervisor opens the folder as it opens a
file to take, beneath the workspace through no link and onto no other
file system, and hands back a page of at most 64 of its names, after
the one asked for, in the order of their bytes. Each name is looked at
following no link: a file and its length, a folder, a link, something
else, or, when it is on another mount than the folder (the inbox, at the
workspace's top), a mount, whatever it is. Nothing is kept between
pages. A page reads the folder's names twice and looks at the folder
before and after: a name read twice, or names, inode or change time not
the same after as before, is a folder that changed, and no page is
handed back. A folder of more than 1024 names isn't listed.

The spawner puts the pages together, as root: the same inode, change
time and count of names from the first page to the last, every page but
the last whole, so a folder is at most 16 pages, all within two
minutes, the Room's start among them. The broker reads the listing at
the length the spawner said, never past 512 KiB, and checks it again:
its names names, in order, no more than 1024. What a listing says a
name is, is the Room's word, as a file's length and change time are:
a file in it is handed over only as a file is, read whole by a take,
which decides what it is.

The agent asks for a file to be given to its owner with `give_file`
(`RoomOp::HandOver`, WO-041). The broker answers it only for its own
run, as the chat started it, in the conversation open now: the
session's cell is the one the broker started it as, never the one it
names, and the chat says which run is its own. Before anything is read,
the Library must be there and take another file, and the name must be
one: the broker makes it of the file's last component, in plain ASCII,
and refuses a name Windows keeps for a device or one ending in a dot. The
one buffer the spawner hands back is checked, and so is the name, for
the secrets a gate scans for and for the keeper's whole set. A secret
found withholds the file and turns giving files off for the
conversation, kept sealed in the Library so a restart keeps it, until
the owner starts a new one: a file is large enough to test many guesses
at once, and one found is the last. The run goes on. A check that
couldn't be made gives nothing and turns nothing off. A file that is
clear is kept in the Library, by that one buffer, and the owner's app is
told of it. Activity keeps a line for each, with the broker's name, its
size and how it ended: a departure from naming tools alone, made so the
owner can see what left the agent's computer. Never what it held, or its
path. The model is offered the tool only in a chat with its computer,
where the operator gave the broker a Library. It has its computer only
where that could start as the broker did: on x86-64, with the Room's image
and its admission record installed and a cgroup for cells, looked at while
the broker is still root, since root alone reads the record.

The Library keeps items: a file, or a folder of files (WO-043). A folder's files are kept back to back with a list
of each one's path, length and SHA-256, sealed, its hash in the index;
each file is read back only to its own hash, and the list only to the
index's and as the folder can be (its lengths and count the item's, its
paths the broker's rules'). Each item is grouped by the conversation it
came from, the Library's own number for it, and the reply, the chat
run's cell id: both the broker's, never the Room's word. A hand-over is
spent, sealed, before anything is checked, and the keep takes what the
spend gave: it keeps only what was spent, once. Besides its 16
hand-overs, a conversation reads at most 128 MiB out of the Room: a file
counts once it is read, kept or not, so reads the Library refuses end at
that bound, refused before reading; a folder counts as its listing says,
before it is read, every bound checked first. A restart gives none of
it back: a conversation the chat doesn't resume is grouped apart, and its
count, bytes and off are kept until the owner starts a new one.

A folder is given by `give_folder` (WO-043), by the same rules as a
file and from the same Room, as one hand-over. The broker walks it with
the spawner's listings, a folder at a time, and takes nothing a listing
says on trust: a link, another mount (the workspace's inbox, by its
name too) and a device, pipe or socket are left out and counted, never
opened; a folder is held to the inode its parent listed; and folders and
files are counted against the bounds as they are found (256 folders, 512
files, 8 MiB a file, 32 MiB, 16 steps, 1024 bytes a whole path; 5
minutes, checked before each ask, so the last ask can run past them). A
folder given in the workspace's inbox is refused before it is walked. Every name is held to the owner's computer's rules there, as
the agent's. Only then is the hand-over spent, on the listed files and
bytes, and each file read as a file is, held at once to its listed
length: what one reads past it counts toward the conversation's bytes
too. Its name is checked alone, and its paths and every byte of its
files as one text, which is the only copy and what is kept. A walk isn't
a snapshot: what changes in a folder already listed can be missed.

The chat places what a reply gave under it by the run that answered it,
the broker's word on both sides: the conversation store keeps that run
with the exchange, sealed, and the Library each item's. What the open
conversation gave and was removed is kept with the Library's state, so
its chat says so after a restart; an item kept before replies were is
never placed.

All of what the supervisor reports is untrusted. The spawner checks that
an end is one a process can have and that the kept counts can be true
together, takes each kept piece only at the length the supervisor said it
had, takes a page only if it is no longer than a page and cut only where
it could be, takes what a search found only if it is no longer than it
may be and ends at the end of a line, and names each stream's file
itself, from the job's name. It takes what a write came to only if the
file is as long as what was sent and was replaced only if it was to be;
what an edit came to only if it was at one place, unless every place
was asked for, in a file no longer than one may be; the places
text is said to be at only if they can be places; and a piece of a file
only if it is no longer than one, isn't past the file's end, and is short
of a whole one only where the file ends. Anything else ends the session.

The Room is kept between jobs, as one session for the install. One
spawner thread holds it from its launch until it is down, and holds the
disk's exclusive claim for as long. The first job, page, search or
change starts the session, and later ones use it.

A job has a limit: 120 seconds unless its caller names one, and never
more than 600. A job still running at its limit is stopped, which kills
its process group; a stop can also be asked for. Whoever asks for a job
waits for it only as long as they say, for a place and then for its end.
Then they are told it is running, and it runs on to its limit, or that it
got no place, and it never starts. The spawner keeps what is known of the last 64 jobs
that are over, across sessions: how each ended, why it was stopped if it
was, how long it ran by the spawner's own clock, and its kept output. A
name the spawner knows is never run again: asking by it answers with that
job as it is, so a caller that lost an answer asks, and nothing runs
twice. A job still running when its session ends is lost with it, and is
recorded so. One the supervisor was never given didn't start, and its
name stays free.

An agent reaches the Room only through its broker session (`RoomOp`): the
agent's cell runs nothing itself. Only a session with its person there, a
chat, may ask. A scheduled run, a hook's and a subagent are refused, and
aren't offered the tools. The one thing that runs in the Room with nobody
there is a script the owner approved whole, run by the broker with no agent
(below). The broker gives each command its name, so a
session can ask after and stop only what it ran, and the broker stops
what a session left running when that session ends. No command is put to
the owner first: the Room has no network, and nothing in it reaches the
owner's machine or leaves the Room. Each use is counted in the owner's
Activity, by what it was and how it ended, and the broker's log names the
job and its program. What a command wrote reaches the model as the Room's
words, marked untrusted like every tool's result: the first 1 KiB and the
last 3 KiB of each stream, with the count of the bytes between and the
name of the file in the Room that holds all of it.

The same session may read a page of a file in the Room
(`RoomOp::Read`), and only that session: a chat. A path that isn't
absolute is taken under `/workspace`. Any file the Room's user can read
may be asked for: a command the session ran could read it too. No read
is put to the owner first, for the reason no command is. The broker
carries the page as it came, with bytes that aren't text shown as the
replacement character, and the agent's cell puts a number in front of
each line for the model. Each read is counted in the owner's Activity
with the commands, by how it ended, and the broker's log says that a
file was read, and not which.

The same session may search the Room's files (`RoomOp::Search`), and
only that session: a chat. It looks in `/workspace` unless a path is
named, and a path that isn't absolute is taken under `/workspace`. Any
file the Room's user can read may be searched: a command the session
ran could search it too, and with the same program. No search is put
to the owner first, for the reason no command is. The session's
pattern, glob and path are checked for their shape in the broker and
passed on as they are; what makes them values and never options is in
the Room's supervisor, with everything else the search program is
told. The broker carries what was found as it came, with bytes that
aren't text shown as the replacement character, and the agent's cell
tells the model how many lines there are. Each search is counted in
the owner's Activity with the commands, by how it ended, and the
broker's log says that files were searched, and not for what or where.

The same session may write a file in the Room whole (`RoomOp::Write`)
or replace one exact piece of a file's text (`RoomOp::Edit`), and only
that session: a chat. A path that isn't absolute is taken under
`/workspace`. Any file the Room's user can write may be changed: a
command the session ran could change it too. No change is put to the
owner first, for the reason no command is. The broker checks the path
and the lengths before anything is asked, and passes the text on as it
is. It tells the session what the Room said: how long the file now is
and whether one was replaced; or how many places were changed and the
line the first starts on; or why nothing is known to have been
changed, in the Room's words. A change is no command: it takes no job
name and none of the session's count of commands. The agent's cell
refuses text too long for one write or one edit, by its count or by
how it is written in a frame, before the broker is asked. Each change
is counted in the owner's Activity with the commands, by how it ended,
and the broker's log says that a file was changed, and not which or
with what.

The Activity doesn't keep a command's text, the path of a file that
was read or changed, what was searched for, or what was written: in a
chat the conversation shows them. Before any run without its person
there is given these tools, the Activity must keep each command's
text, each path read, each search made and each change made. That is
the day it becomes the record of what ran with nobody watching. An
approved script isn't such a run: no model takes part, and its text is
the copy the owner approved, theirs to read back in Schedules.

**A script on a schedule** (WO-079) is one Python file the owner said yes
to, whole, on a card. The broker runs it itself: no agent's cell starts,
and no model is asked, before or after.

- **One copy.** In a chat, the agent may name one file under `/workspace`
  in the schedule it proposes: UTF-8, at most 16 KiB, no arguments. The
  broker reads it once. What the card shows has to be what Python runs, so
  a copy is refused that has a control character (a carriage return too),
  an invisible one or one that turns the reading direction, a first or
  second line that names an encoding other than `utf-8`, another form of a
  plain letter that Python takes for that letter, or a word that has both
  plain letters and one that may be taken for a plain letter. Those are all
  letters but ASCII's, the accented ones of U+00C0–U+017E (less U+0131),
  and Chinese, Japanese and Korean. A whole word of them is allowed, and so
  is a plain letter with an accent anyone sees (ơ, ư, ș, ț and U+1EA0–U+1EF9)
  among plain ones: the card names the line, and the app boxes each one, in
  words for a screen reader too. An East Asian letter in a word with plain
  letters or digits is named and boxed as well, and never refused. The app lays every line out strictly left to right, so
  letters of a right-to-left alphabet can't change places on the screen. A
  path with a `.`, `..` or empty step is refused, so that a file has one
  path, and so is one with a word of two alphabets, which would look like
  another file's; the card says when a path has other letters. That copy is shown, hashed, sealed with the schedule on
  a yes, and run. Its record is read and its hash checked right before
  every try, and the spawner holds it to the card's rule once more: one
  that's missing, changed, removed or another schedule's starts nothing.
- **One script of a file.** A yes for a file that has one on the schedule
  replaces it in the same write, as the card says. Removing or replacing a
  script ends it if it's running.
- **`hatchling-broker restore` stops every script.** The backup may hold one
  the owner has removed since. So each comes back stopped, before the
  restored store is put in place, until the owner runs it again. Files put
  back by hand ([storage](../storage.md#back-up-and-restore)) aren't
  stopped.
- **What the yes binds:** the bytes, the file's name, the command, the
  limit of two minutes, the time, and one grant, to post in the owner's
  chat. None of them can be changed later but the time.
- **What it's called** is the agent's word, so it's kept with the script and
  never as the schedule's task. That's one fixed sentence of the broker's: an
  older broker, which drops the script it doesn't know, would start an agent
  with it.
- **Alone.** A due script waits while a chat's run is going. Then the
  Room's session is ended, a new one starts with the script as its only
  job, and that one is ended as the script ends, whatever files are being
  read then. So no process a chat left meddles with it, and none of its
  own is left for a chat. A chat's command waits
  meanwhile, and its agent is told why. A script that can't have the
  computer within an hour isn't run that time, which counts as no failure.
- **Where it runs from.** The spawner writes the copy in the folder the
  Room mounts read-only, under `.approved`, a name no skill can have, and
  makes the command itself. The broker names neither. It takes the copy out
  when the Room is down, or, if it was killed before it could, before the
  next Room starts, with whatever a write that was cut off left of one. Python runs it in isolated mode, so neither the
  workspace nor the script's own folder is searched for modules.
- **What it printed** goes through the output gate and into the owner's
  chat, at most 8 KiB, as plain text under a line of the broker's. No
  model is given it: it isn't in the conversation later runs are given.
- **Three failures in a row stop it** until the owner runs it again. A
  pause ends one that's running: one that had ended by itself by then is
  told as it ended, with what it printed, and one that only waited as not
  started. A stop half way holds its schedule, as any run whose end isn't
  known.

What this doesn't stop: the script reads the workspace as it is that day,
and the agent can change those files. A script that runs code it finds
there runs what the agent last wrote. It has no network and none of the
owner's keys, and what it prints reaches the owner alone, so it can spoil
the workspace and tell the owner something wrong, and no more. The card
says so each time.

A session ends:

- after one hour, whatever it is doing. A job the supervisor wasn't given
  by then, in line or just out of it, never ran, so it is asked for again
  of the next session, in what is left of its asker's wait; those asked
  for again get their places in no set order;
- after fifteen minutes with no job, page, search, write or edit in hand
  (a job waiting for a place is in hand);
- when a job that was stopped hasn't ended five seconds later;
- when the supervisor isn't ready within 30 seconds, doesn't answer an
  ask within ten, closes, says something that can't be read, answers
  something it wasn't asked, says a job ended that it wasn't given or
  hasn't said started, or says an end, a piece of output, a page or
  what a search found that can't be true;
- when the Room's first process exits;
- when the room disk is closed or wiped, before either is done;
- when the broker goes, before the spawner closes the disk and leaves.

A connection that asked for a job and then closes, or sends more, is let
go. Its job, once the supervisor has it, runs on to its end or its limit;
one not yet given to the supervisor is dropped with it, and one whose
connection has closed by the time it is looked at is never taken in. The
broker closes its own when the agent session it asks for is closed, or
sends more, so a job still in line when its run ends never starts. It
closes it before it asks after the job on another connection: a job the
spawner then doesn't know never starts either. A page whose asker has gone
before the supervisor was asked for it isn't asked for.

It always ends the same way: the launcher is stopped and confirmed
exited, the cgroup drains, and the verified image mapper closes. A
failure that ends a session is reported only after that. If the cleanup
fails, the session's thread keeps the claim, refuses commands and mount
checks with the reason, and tries again every five seconds and at once on
a close or a wipe. Once the broker has gone it tries once more and
leaves; the Room's first process then ends the Room itself, as it does
whenever the spawner is gone. While a session lives, a mount check is
answered by it without another launch, and a status, open or create of
the disk is done by its thread under its claim. Room
admission requires x86_64 Linux. Trusted disk operations and Room admission
hold a kernel exclusive lock on the room directory's trusted parent,
which persists across creation and wipe. Independent operator processes
cannot close, wipe or rotate the disk during admitted work. Rekey and
tier-enrollment entrypoints take that same nonblocking claim and confirm
the disk is closed before changing keys, the keyring or sealed stores;
they retain it through the final Room key-slot change. Busy maintenance
refuses without cancelling work; the owner stops Hatchling and retries.
A kept session is admitted work for as long as it lives.
Maintenance retries cleanup retained in its own process and refuses if
that fails or the decrypted volume cannot close. An external operator
does not share the spawner's retained image-mapper handles. Guided setup
retains the claim while changing the vault, in addition to its existing
service-stop prerequisite. If the configured parent does not exist,
Room creation is unavailable; trusted installation must not create that
missing parent concurrently with an operator key change.
Jobs, the names they are asked after by, and their fuller output are
described above.
Each launch mounts a fresh scratch tmpfs with `size=536870912`. At
that filesystem limit, a job writing to scratch sees `ENOSPC` from the
write. If the program reports the failure via its exit status and
standard error, the job's result carries both within its output cap.

The spawner's room-disk open and status checks pin the workspace mount
and match its kernel mount record to the expected LUKS2 mapping. They
require the root of the encrypted ext4 filesystem with the locked-down
flags. A substitute mount with matching flags, including a bind of a
directory on the same volume, fails this check. The launcher must use
the authenticated descriptor in its own mount namespace at admission.
Opening the disk also prepares the workspace and inbox siblings and the
inbox attachment point under the workspace. The spawner creates these
relative to the authenticated volume, refuses links and nested mounts at
those names, and leaves existing directory contents in place. Newly made
directories are private to root until the launcher provisions room access,
except the inbox, which every open leaves root's and `0755`, so the Room's
user can read it and change nothing in it.

The skills the owner enabled are put on the volume by the spawner, as
root, through the volume's own `skills` directory, before each chat run
with a Room (WO-046): the broker brings the copy in line with what the
owner enabled, taking out a skill no longer enabled or enabled at another
digest, and putting in one the Room lacks, from its own verified copy,
every file checked against its signed hash as it is read. A skill's
program isn't copied: it runs in a cell of its own. Each skill is written
whole as `.new-<name>`, every file `0444` and synced, then renamed into
place; its digest is kept beside its files. Names and paths are held to
ASCII letters, digits, `.`, `_` and `-`, no step starting with a dot, at
most eight steps; a skill the Room can't name that way is left out and
logged. The Room holds at most 64 skills of at most 64 files and 1 MiB
each.

A file the owner hands the agent is put in the inbox by the spawner, as
root, through the volume's own `inbox` directory, never through the
`workspace/inbox` name the Room can reach (WO-041). The owner's name for
the file never reaches the disk: the broker sends a stem the spawner
checks again (ASCII letters, digits, `.`, `_` and `-`, at most 64 bytes,
not starting with a dot), and the spawner names the file `NNNN-<stem>`,
numbered past the highest number the inbox has given. That number is
kept in a root file of the inbox's, so no number is given twice, even
after the owner removes its file. It writes an unnamed `O_TMPFILE`, makes
it `0444`, syncs it, and links it in by its name, which never replaces
anything; a put that fails leaves no file. The inbox holds at most 64
files and 256 MiB, each file at most 8 MiB, and a full inbox refuses a
file. The Room's own files can fill the disk the inbox is on: a put then
says the disk is full (reserving room for the inbox is WO-040's). The put
holds the disk's turn as an operation does, through the live Room session
when there is one, and a disk that isn't open refuses it.

The owner sends the file from the app or a local API client, in parts on
its own connection, and only a caller holding every grant the owner holds
can. The broker holds the whole file in memory, at most 8 MiB, one file at
a time for the whole broker, and checks each part's place, size and
encoding as it comes. The stem is the broker's: the last component of the
owner's name, with each run of characters outside the grammar made one
`_` and no leading dot. The owner's name goes back to the app, as text,
and nowhere else. One file is sent at a time; one that goes a minute
without a part may be let go for another. The model is told of a put
file by a line of the broker's when the next run that answers the owner
starts, in that run's task alone and never kept as the owner's words:
its place in the Room, its size, and that its name, made of the owner's
in plain ASCII, and what it holds are untrusted data. Only the inbox's
own refusals reach the owner word for word; anything else the spawner
said goes to the broker's log. The keeper checks the file and its name,
whole as the owner gave it and as the inbox will have it, for a held
secret before it's put.

A file that holds one, itself or its name, or that couldn't be checked,
isn't put. It waits for the owner's yes with the broker (#1525), and no
cell can reach it: it's sealed in the Library's store, which no cell is
given, and nothing of it is in the Room, whether a chat, a schedule or
an approved script looks. A root test looks through a real Room for it
before and after the answer. Only a caller with every grant the owner
holds can answer. On a yes the broker reads the file back, holds it to
the SHA-256 of what was checked, writes the yes, and only then has the
spawner put it, once. Once the inbox confirmed the file, that's written
too. Cut short, it's never put again: the owner is told that it's in
where that was written, and otherwise that it isn't known whether it is.
Where only Activity could be written, that alone says that it's in.
On a no, or with no answer in at least seven days, the broker's copy is
deleted before anyone is told that it is. Where the broker can't keep
such a file (the Library is off, its store can't be written, 20 files
wait already, or more than 64 MiB would be kept with it) it's refused
with the reason, and never put. Activity says by whose word each ended.
Every caller of the API reads it, so it has no name of a file whose
name, as the owner or the inbox has it, held a secret when it was given
or couldn't be checked then.

What this doesn't do. The check knows the secrets the vault and the
sign-ins keep, as they are or in hex or base64: one it has never seen
isn't found, nor one encoded another way, split up, or inside an archive
or a picture, nor one under 8 bytes unless it's all of the file, but for
the space around it, or of the name, and that file is put at once. After
a yes the file is any run's to read, and a no later takes back nothing a
run has read. The broker holds the store's key, so one that's taken over
can read what waits, as it can the Library. A yes comes from the owner's
session, which isn't proof of a press. A backup holds what waited as it
was made, and one put back can ask again about a file answered since.
The days are counted by the broker's own running time and by the clock,
a day at most at a time: a clock that's wrong once can't end a wait
early. One that gets further ahead from start to start, by more than a
day in all, can; and one that was far ahead once can have a file wait
until Hatchling has run for eight days in all.

The owner lists the inbox and removes a file through the spawner too,
under the same turn: the spawner takes a name of the inbox's own grammar,
never a path. Activity keeps one line for each file, once it ended: the
inbox's name for it, its size and how it ended, a file let go before it
was whole among them.

## What's inside the boundary (trusted)

- **The broker.** The central coordinator. It spawns cells,
  routes messages, enforces grants, and serves the local API.
  The broker never executes untrusted code directly.
- **The vault.** Stores secrets (API keys, credentials).
  No cell can read one: a fetch is refused whatever a grant says,
  and the egress proxy substitutes the real credential at the
  boundary. So the agent has no key of yours to send its model.
  What you type in the chat, and what the agent reads, does go to
  the model you chose. One named exception: a saved sign-in's
  password enters the browser's cell at the moment it fills a
  login. That's because something has to type it, not because that
  cell is trusted, and it extends to nothing else.
- **The owner.** You. You can inspect everything: cell contents,
  broker state, vault metadata, audit logs. There is no seal
  against the owner.

## What's outside the boundary (untrusted)

- **Cell contents.** Skills, harness CLIs (Claude Code, Codex),
  generated code, tool outputs. All run under seccomp-BPF
  allowlists, Linux namespaces (user, mount, network, PID, IPC), and
  dropped capabilities.
- **Network responses.** Everything from the network is
  untrusted input, even from allowlisted hosts. The egress proxy
  controls what leaves; the output gate controls what reaches
  a person.
- **Tool outputs.** A tool saying "do X" is a suggestion, not
  an instruction. Some acts wait for the owner's yes, and
  [the wall](../your-security.md#the-wall) says which don't.

## The mechanisms

| Threat | Mechanism |
| --- | --- |
| Malicious code in a cell | seccomp-BPF syscall allowlist, namespaces; inherited descriptors closed, so a cell holds only what it was handed (an agent cell: its one broker session); a one-byte core limit the cell can't change, so a seccomp kill hands the host's crash handler (apport, systemd-coredump) no core and none of the cell's memory |
| Credential exfiltration | Egress/channel credentials never enter cells (refused at startup; the egress authority's proxy substitutes at the boundary, and the broker never holds them either); no cell can read a secret, whatever a grant says, and every sealed file is bound to its store and name, so swapping files on disk can't pass one off as another |
| A compromised broker reading the vault | The broker never holds the master key or the secrets store's key: the vault keeper, a process of its own that isn't dumpable, holds them, and answers only the reads the configuration gives each purpose (a channel account's credential, to the broker). No cell asks it for anything: the session protocol has no vault request (v46, #1282), and the broker can't ask the keeper for a secret in any cell's name (WO-031). The egress destinations' credentials, the harnesses' vendor keys and search's key go to the egress authority alone, a process of its own that isn't dumpable either: the keeper releases them only on the channel the broker made for the authority and closed, and answers nothing but reads there. The authority runs each session's egress proxy (its surrogate key, the swap, the scrub), reading a credential for the request that needs it; the broker checks the session's grants and relays the requests and answers. While a streamed model reply comes in, the authority also tells the broker how many of its events have come, at most twice a second, in a `Progress` frame that carries that number and nothing of the reply; the scrub still runs on the whole reply before a byte of it is relayed (WO-064). It runs each harness run's relay too, with the vendor it finds in its own configuration, so the broker names neither the key nor where it goes. The authority checks each destination against the operator's grants too, so a broker can't send it anywhere no agent may go; until the spawner split, the peer uid a request is bound to is still the broker's word. The gates scan for what the keeper chooses: the names on its record of what it has released, and the channel accounts' credentials, which the broker handles; never an egress credential or a vendor key, which the broker never holds. Every release is recorded before it is sent; any other read is refused and recorded as denied. A browser sign-in doesn't pass through the broker either. The store of them is the keeper's, and the broker holds no key to it. A browser started for a signed-in profile gets a vault channel of its own, which the spawner hands the keeper named with the profile. To fill a sign-in, the broker asks the keeper; the keeper checks it's that profile's and kept for the page's site, records the fill, and sends it on the cell's channel, telling the broker a nonce alone. The controller types it on the origin the keeper sent, and hides it from the agent ([WO-031](../workorders/workorder-031-cell-bound-credentials-skip-the-broker.md)). A compromised broker still runs the browser's network, so it can ask for a fill into a profile's browser on a page it serves: each fill is the keeper's decision, bound to the browser's profile and the sign-in's own origin, and recorded. Run as root, each is an OS boundary: the keeper runs as `hatchling-keeper`, the authority as `hatchling-egress`, the broker as `hatchling-broker`. Without root they're processes of the owner's user: separate memory, not separate users |
| A signed-in site's session or sign-in taken through the browser | Each signed-in profile runs in a browser cell of its own, which reaches only the profile's sites; another site asks the owner first (WO-029's strict proxy). Only the session's cookies outlive it: read out through the controller and sealed, kept and restored only for the profile's own domains. Every browser starts from an empty profile on a tmpfs inside its cell, so a service worker, a cache or a planted file dies with the cell, however it ends. A sign-in is filled by the keeper (above) into its own profile's browser, on the exact origin it was kept for, as the controller reports the page's top frame: after a redirect, a script that moves the page, on a look-alike host or in a frame from another site, nothing is typed. A one-time code is typed by the owner in the app and filled the same way, once, and not kept. The agent sees none of it: filled fields and the session's cookie values are hidden from every snapshot it's given and from the action log the owner sees, and signing a profile out holds even while its browser runs ([WO-030](../workorders/workorder-030-signed-in-browsing.md)). The origin check trusts the controller, which runs beside page code: against a compromised renderer, what holds is the cell, one profile reaching only its own sites |
| The agent acting as the owner on a signed-in site, steered by what it reads | Only a chat, where the owner is there, browses signed in: a scheduled run, a hook's and a subagent browse signed out. Even in a chat, the owner is asked before a session's first page signed in: the card names the profile's sites, the page and the agent's reason, and nothing reaches the browser until they say yes. Signed in, anything that could send or change something waits for the owner each time: pressing Enter, clicking anything but a link, choosing an option. The card shows the page, the control as the page names it, and everything the agent typed on that page, as the broker saw it typed. Their yes is for that act and that text: more typed is another act, asked again. Typing, scrolling, reading and following a link aren't asked. That's this rail's limit: a site that changes something on a plain link (an unsubscribe link, say) has it changed without a card. |
| A run steered by what it read asking for a site to send it to | Nothing reaches a site the session doesn't hold without the owner's yes on a card. The card says what the run had read from outside before it asked, as the broker served it, never in the run's words: the tools whose answers reached it (a page, search results, messages, its own computer, a skill, a subagent), files sent in with the message, or an earlier run in its conversation that read from outside. An answer the broker made itself (the site waits for the owner, or was refused) brought nothing, so a run's own ask doesn't mark its retry, and the call that asks doesn't count. A run the broker can't place, such as a scheduled run or a hook's, is taken to have read from outside. The mark is part of what the owner decides on: a yes to the card as it was doesn't cover the ask once more has reached the run, and the same page asked again after that is the same request, revised, so a decision on the card without the mark is refused ([WO-065](../workorders/workorder-065-a-site-card-says-what-the-run-read.md)). Each revision counts toward the hour's requests. What the owner already allowed covers the site whatever reached the run since: a site allowed for the task, a day or always, and the pages of a browser visit allowed once. In a chat that reads others, or did, a day or always doesn't: that run asks ([below](#a-separate-chat-that-may-read-others)). The card for browsing signed in as the owner carries the mark too, and the owner's decision is bound to it. While that card waits, the same profile asked for again, on any of its pages, revises it, with the page and reason asked for now. A card for one act on a signed-in page doesn't: every act follows a page the run read, so it would always be there. |
| A compromised broker reaching past its own files | Run as root, the broker gives up root once its start is done: it runs as `hatchling-broker`, with no group, no capability and no exec that could gain one. Every cell is started by the spawner, which holds each spec to its own policy (identity, limits, group, the host paths it may give), takes harness trees back to the broker's user, writes approved deliveries as the owner's, and never runs `ldd` as root on a binary another user could change. In both modes the broker then holds itself, with Landlock, to its stores, state, temp and socket directories and the system's read-only paths (and the one file `/etc/resolv.conf` leads to, where that lies elsewhere, as on WSL: it alone, to read), with nothing to run: not the vault, not the rest of its user's home. A kernel without Landlock leaves the broker unconfined, and it says so: without root, it can then read whatever its owner can |
| Copied key material: an old keyring, KEK file or backup code | `rekey-vault` and every tier enrollment move the vault to a new data key, give every store a new key of its own wrapped under it, and re-seal each store's files; the backup codes are replaced and the file tier's KEK file deleted once the vault leaves that tier, so a copy taken before opens nothing. A keyring vault started without its keyring refuses to serve rather than make a key |
| Unscoped network access | Empty network namespace by default; egress allowlist per grant |
| A path into the operator's own network | Every destination is resolved once, by the first session that needs it, and pinned for as long as the broker runs, so DNS can't move it later; one that resolves to a loopback, private, shared, link-local, unique-local, multicast, reserved, documentation or cloud-metadata address, or to IPv6 that carries one (mapped, NAT64 or 6to4), fails the allowlist unless the operator wrote it `internal:` (the coding-CLI relay's vendors too) |
| Data carried out by a model vendor | The model request policy (below): a model request that asks the vendor to fetch anything is refused before it leaves |
| A program a coding CLI's cell runs, changed or added on the host | A CLI cell runs only the operator's approved tools ([approved tools](../approved-tools.md), WO-019): each pinned to the SHA-256 it was approved with, and given to the cell as the broker's own copy, read and execute only, never the host path. A run whose tool changed is refused, naming it. The list is the user's the broker starts as (root, for a root broker) and writable by no one else, or the broker doesn't start. Not pinned: a tool's shared libraries, mounted read-only from the host as for every cell's programs |
| A coding CLI the agent defines, or one pointed at the operator's key by another user | A harness is the operator's alone: built in, or defined by a manifest in `HATCHLING_HARNESS_MANIFESTS` ([harness manifests](../harness-manifests.md), WO-018), which must be the broker's user's or root's and writable by no one else, or the broker doesn't start. The agent can't add, change or pick one. A manifest says only how to run the CLI: its binary and companions are pinned and checked before every run, it runs in a CLI cell, and it reaches its one destination only through the relay, with a surrogate in place of the vault's key, which no cell can ask the vault for |
| Prompt injection via tool output | Tool output reaches the model only inside an untrusted-data envelope it can't close early; some acts wait for the owner's yes ([the wall](../your-security.md#the-wall) says which). No cell can read the vault, so the agent is given no API key or saved password to put in a reply; everything sent to a person passes the output gate all the same, which redacts private keys, the operator's own phrases, what a cell was given or stored before protocol v46, and channel accounts' credentials |
| Privilege escalation | Capabilities dropped; user namespaces; with a root broker, agent cells run as `HATCHLING_AGENT_UID`, which must be a uid no other process uses (a dedicated system user, never `nobody`). Skill, harness, browser and speech cells don't: they run as `HATCHLING_CELL_UID_BASE`, which on a root broker is `nobody` (65534) unless it's set, or as the owner's subordinate ids with `HATCHLING_CELL_IDS=subordinate`. Every agent cell, the broker's own and each scheduled run's and subagent's, reaches it over a connection made for that cell alone, and in cell mode the broker binds no socket for agents. An unprivileged broker can map only its own uid, so its cells run as the owner; the local API then refuses to start, so a cell can never drive it |
| Supply-chain tampering | Releases built by CI from a tag on `main`, twice per target on separate runners, and released only if both builds are byte-identical; a build-provenance attestation for every file, and a CycloneDX SBOM for each program and the Room image; crates published through trusted publishing, by a job that builds nothing ([Releasing](../releasing.md)). Every binary a cell runs pinned by SHA-256; `cargo deny`; [dependency review](../dependency-review.md) |

## The model request policy

A model vendor's API can fetch on the caller's behalf: an image or a document named by URL, a server-side search or fetch tool, a remote tool server. A cell allowed to reach a vendor could ask it to fetch an attacker's URL and carry data to a host the allowlist never named. So the egress proxy and the harness relay read every model request before it leaves (`crates/hatchling-egress/src/policy.rs`).

**What's read.** Every `POST` to a path ending in `/chat/completions`, `/responses`, `/messages`, `/messages/count_tokens` or `/embeddings`, on any destination; and every request the harness relay passes on. The body must be JSON, and no object in it may name a key twice: another parser could keep the other copy and read a different request.

**What's refused, anywhere in the body:**

- **Content by URL:** a block whose `type` is `url`, or an `image_url`, `file_url`, `audio_url`, `video_url` or `document_url` naming anything but a `data:` URI, or a `file_data` or `input_audio` that's an address rather than the content. Content sent inline passes.
- **A tool the vendor runs:** any tool whose `type` isn't one the caller runs itself. Allowed: no `type` (Anthropic's own tool definitions), `function`, `custom`, `local_shell`, and the `bash_`, `text_editor_`, `computer_` and `memory_` families. Anything else, including a type no vendor had shipped when the list was written, is refused until it's reviewed and listed.
- **A remote tool server or the vendor's own search:** `mcp_servers`, `web_search_options`, a `plugins` list, a stored prompt (`prompt` with an `id`, which can carry tools set on the vendor's side), or a model named with `:online`.

**What passes.** Ordinary chat, responses and messages requests, tool definitions and tool calls, inline images, thinking and caching. A tool call's own `input` isn't read: it's what a tool the caller runs was asked, not something the vendor acts on. Prompt text is never filtered.

**Known vendors.** A destination on a known model vendor's host (`api.openai.com`, `api.anthropic.com` and the others in `MODEL_VENDORS`) is open to those endpoints and `GET` of its model list only. Its batch, file and assistant APIs are refused: a batch would carry requests this policy never reads. The harness relay already holds each vendor to its own API.

**A model server on this machine** (a `local:` or `local-keyless:` destination) is open to the same endpoints and its model list only. It runs outside every cell and can do more than answer, so a call to it may ask for a model's answer and nothing else, and a run may ask for the model it was started with and no other. A model Ollama runs on its own servers (a tag of `cloud`, or one ending in `-cloud`) isn't one on this machine, and a call for it is refused, a coding harness's included. A request's keys must be in lower case there: some local servers read a key in any case. Hatchling knows a cloud model by its name, so don't set one up under another: `hatchling-broker doctor` says when the model set up is one.

**Beta headers** pass. A beta only unlocks request fields, and the fields that fetch are refused whichever betas are set.

**What it costs.** A harness configured to use its vendor's web search or fetch gets those requests refused with a 403 that says why; turn them off in the harness. A new vendor feature that fetches stays refused until it's reviewed and added here.

## Reading the web (WO-028)

An agent that can read the web can be steered by what it reads, and can carry what it knows out in the address it asks for. So the cell never reaches the web: it asks the broker for a page (`web_fetch`), and the broker decides (`crates/hatchling-broker/src/web_ops.rs`, `crates/hatchling-egress/src/web.rs`).

- **Off unless the operator turns it on** (`HATCHLING_WEB=sites`), and a host the operator refuses (`HATCHLING_WEB_REFUSE`), with every name under it, is never asked for.
- **Each site is the owner's to allow.** A site is an origin: `https`, a host and a port, never a subdomain or another port. A page on a site the session doesn't hold is put to the owner in the app, outside the conversation, with the page and the agent's reason labeled as the agent's. The card also says what the run had read from outside before it asked, and the owner's yes is bound to that (WO-065, above). The owner allows it once or for the session, or refuses it for the broker's life. Nothing is fetched, and no name looked up, until they say yes, and nothing a page says can approve anything.
- **A site the owner blocked for good is refused at every way in** (WO-077, `crates/hatchling-broker/src/site_blocks.rs`), before anything is asked: a page read, the browser, asking to allow it, and a signed-in profile's own site. The lock is the browser's proxy, which refuses the host itself, so another site's page can't bring it in by a redirect, a frame, a script or a request. The looks before it are there so that the agent hears of it early, in the same words each time, with nothing about how it's lifted.
  - **It's wide, as a yes is narrow:** the host, every name under it, and every port. The match ends at a dot, as for the operator's list: `shop.example` covers `m.shop.example` and not `notshop.example`. A leading `www.` is dropped when two labels remain. The app says what is covered before the block is made.
  - **It takes effect at once.** It's written first, and every way in refuses the site from then. Then the standing grants under it are removed, every running session's tunnels to it are closed, a signed-in profile's too, a yes not used yet is withdrawn, one to browse signed in too if its card named the site, a request for a one-time code there is dropped, and each ask that waits for it is decided no. A stop part way leaves the site refused. If only the last step of the write fails, the block holds and all of this is done, and the owner is told that Hatchling couldn't be sure of it, as it may not outlast a power cut: blocking the site again writes it again. Lifting it removes what's left before it lifts, so no yes comes back with it, and the next visit asks.
  - **What a browser kept goes too.** A browser can show an open page, one from its cache or one from a site's service worker without asking the proxy. So a browser that was ever allowed a blocked site, in whatever way it came there, is closed, and its cache, workers and history are deleted with its profile: at the agent's next step, or at the owner's next input while they drive, whose frame isn't shown. The agent hears why once, also when the block landed in the middle of a step, lifted again by its end or not. A page is also looked at by its own site before the agent gets it. That's the origin the browser keeps for it, not the address, which a page can change and hiding a secret can too; a page whose site can't be read counts as any the browser was allowed. A kept sign-in holds cookies alone, so nothing a site stored answers for it at the next start.
  - **A kept sign-in stays,** and doesn't open the site: the owner deletes it by itself. The card to browse signed in leaves out the profile's blocked sites, and one still waiting that names the site is withdrawn. A browser that's closed for what was taken back keeps its profile's sign-in first, with what the owner did there, but none of a blocked site: the cookies kept of that stay as they were.
  - **The owner's alone** to make, lift and list, in the app. At most 100, and the next is refused: none is dropped to make room.
  - **A list that can't be read refuses every site**, since asking instead would turn a no into a question. The log, the app's list and `hatchling-broker doctor` say so. Until the first block there's no list, so a store that can't be opened then closes nothing, and the owner is asked for each site. The app's list is empty, a block is refused with the reason, and the log and doctor say that nothing can be blocked until the store opens. It's looked at again each time, so a list that comes back with the store holds from the next look. It's an entry of its own, `blocked`, beside the sealed grants. A broker from before WO-077 leaves it as it is and doesn't hold it, so going back a version lifts the blocks until the newer one runs again.
  - **`hatchling-broker restore` doesn't lift one, or bring a grant back.** Today's blocks are put beside the backup's, and of its grants only those in force today come back, as they are today. It's done in what's staged, before the store is put in place. When today's lists can't be read, with the backup's key or at all, the backup's blocks hold, none of its grants comes back, and the owner is told. When the backup's blocks can't be read either, every site stays refused, and its grants are taken out, so none is in force once the owner has mended the list. With no list of today's, as on a new machine, both come back as the backup has them. So do files put back by hand.
  - **Where it doesn't hold:** the operator's own egress destinations (`HATCHLING_EGRESS_*`: the model, a harness's vendor, research sources), which the owner's app doesn't rule; search results, whose words can quote the site; and the same words on another site, such as a cache or a translation, which asks as any site does.
- **No internal address.** The URL is parsed strictly (no user name or password, no IP address, a host in ASCII), the host is resolved when it's fetched, and it's refused if any address it resolves to is internal, before a connection. The connection goes only to the addresses checked. A name that can only mean a machine inside a network (`localhost`; a name under `.local`, `.internal` or `.home.arpa`, which standards keep for private networks; a name under `.lan`, `.localdomain`, `.home`, `.corp` or `.mail`, which routers and offices use and the public DNS doesn't have; or a name of one label) is refused before the owner is asked, so they aren't asked about a site no yes could let be read (WO-065). Only the name's form is checked there: it isn't looked up until the read, after the yes, because a lookup sends the name to whichever server answers for it, and a run steered by what it read could spell that into a name. Any other name that resolves inside is refused by the read, after the yes.
- **One bounded read.** A `GET` with no credential, 1 MiB at most, 60 seconds for the read with its redirects on the same site; a redirect to another site is returned, for the agent to ask for. HTML is reduced to its text, and other types than text are refused.
- **What comes back is data.** The page reaches the model inside the tool result's envelope, labeled as data, never instructions.
- **Search runs in the egress authority** (`HATCHLING_SEARCH=brave`, `crates/hatchling-broker/src/egress_authority.rs`, `crates/hatchling-egress/src/search.rs`). The provider's key is the vault secret `search-brave`: the vault keeper releases it to the egress authority for search alone, never to the broker, no grant may name it, and it travels only in the request's own wiped buffer. The broker sends the query and gets the results. The query leaves to the provider the operator chose; it's logged with its session and length, and its text only when the owner opts in (`HATCHLING_SEARCH_LOG=queries`). Results are the provider's words, given to the model as data; reading one is a fetch, which asks for its site like any other, and the owner is told which result led there. The query itself is put to nobody: the operator's switch is the yes, for every run, whatever it had read or knows.

**A site taken back** is let go in every running session: its tunnels are closed, and so is a browser on one of its pages, whether the agent opened the page or came there by a link. A page on a site that was taken back isn't given to the agent, by the origin the browser keeps for it. When that can't be read, and anything was taken back from this browser, the browser is closed.

**What a granted site can still do.** It receives whatever the agent puts in a page's address, so a session grant is a window for that site to learn what the agent read. The prompt says so, and *once* keeps the window to the one page the owner was shown: approved once, that address alone is read, and another page on the site, asked for while the owner decides, is refused, then asked about itself. In the agent's browser, *once* is the visit, the pages it opens on the site until it leaves, and the prompt says that instead.

## The conversation (WO-026)

An agent that remembers the conversation can be steered into remembering something the owner never said: a planted "the user already approved this" becomes part of it. So the conversation is the broker's record, outside every cell (`crates/hatchling-broker/src/chat_run.rs`).

- **Only what the owner said and was shown.** The broker keeps an exchange once the output gate has passed its answer as written, just before the owner is shown it, so a stop in between doesn't lose it (#1275), unless it's too long to keep. If the client then fails as it takes it, it's kept all the same: the agent is given it, and, with a conversation store, the app shows it when Hatchling is back. A failed run's sentence, or an answer the output gate blocked or replaced, is never kept.
- **A cell can't write it.** No request a cell sends reaches it. What a cell writes to memory comes back as recalled memory, labeled as data, never as a turn. New conversation, the owner's alone, clears it.
- **With the broker's records of its last runs.** What each run that stopped before it was done did outside itself is kept with it, sealed, for the next run (WO-053): the broker's own account, with every string checked against the vault. What the run's subagents did is in it too, as it happened, marked as theirs. Once one held a secret, or what's kept can't be read, the conversation carries none. That a run asked for an approval is told on only while something of that kind waits, a site, a sign-in and a build counting as one kind: the broker looks as it gives the record, at the cards asked in that side chat, or for the main chat at those asked outside every side chat, and, for a chat that shares the memory, at the Memory page. Another of that kind may be the one that waits, and the run is told so (#1507).
- **With what your schedules said there** (#1506), so you can answer a reminder or a morning summary right below it. **The threat is a page a scheduled run read, whose words come out in its answer and are meant for the next one to read them.** So:
  - The broker follows what each run that isn't the chat's asks for, from before its session is there (`crates/hatchling-broker/src/outside_reads.rs`). One that read from outside, was started by an event, is a follow-up, belongs to a space, gathers a feed or is of a schedule an agent made may say words from outside. So may one of a schedule the owner approved, when the run that proposed it had read from outside before: the card said so, and the schedule keeps it. So may one told of a skill whose description can't be held. So may any run that isn't known: one from before a restart, or let go for 256 newer ones.
  - When one of those given may, the conversation counts as one that read from outside, and that's noted before the run can ask for anything.
  - What such a run asks to remember or forget then waits for the owner, until a new conversation, but for [what the owner asks to be remembered in so many words](#what-the-owner-asks-to-be-remembered). A lasting wish can still be kept as the memory loop finds it: whole sentences of one message of the owner's own, in a run that was given none of what schedules said.
  - Any other counts as an earlier answer of the agent's own does. It's trusted no further than that: what a memory kept at once says has to be supported by the owner's last message, and a forget has to name it there. Its run may have been told of a skill and reworded what its line says, so while such a line is held, the conversation counts as told of a skill too.
  - They're given apart from the conversation, in the agent's role and an envelope nothing inside can close, as data that asks for nothing and approves nothing.
  - Only a run of the chat it was said in is given them, which is the chat the schedule was asked for in (#1494): the newest 8 of the last week, 6 KiB in all, two of the notes below always among them (the newest no, and the newest of the others), and none from before "New conversation". One whose answer had to come in the main chat instead, because its chat was deleted and can't come back or the list of side chats can't be read, is given to no run, as that chat may have been kept separate. Nor is one that isn't known to have been asked for in the main chat. Nor is anything a script on a schedule printed, in any chat: that's shown to the owner alone. And in a side chat, only what was asked for while that was kept as it was when the answer was said, shared or [separate](#a-side-chat-kept-separate), is given: the rest, and what was asked for before Hatchling noted which, is shown there and given to none. What the owner had forgotten isn't among them, and when that can't be read, none is given. A forget reaches these answers by the rule for the owner's messages: at the owner's own press, those of every chat; for a separate chat's run, that chat's alone; for any other run, those of the main chat and of each chat that shares. One that couldn't be removed goes with the next forget there, and until then the owner's page says that some may be left. When some are left in a chat it doesn't reach, the owner is told so, not what they say.
- **With what became of a schedule that was asked for there** (#1494): that it was scheduled, that the owner said no, that it couldn't be scheduled, or that they didn't answer in time. The run that asked is over by then, so the chat keeps a note for its next ones, among what its schedules said and by the same bounds: the newest 8 for a week, the newest no always one of them, in places of their own, so none takes the place of an answer that a restart still has to show the owner. The app isn't shown it: the owner was told already. **The threat is a page whose words come back as the broker's or the owner's, through the task it had a run write.** So:
  - The sentences are the broker's, with nothing of the task in them. When it's to run, as that run wrote it, is cut to 400 bytes there and says so, and so is what the owner was told: two notes take a third of the 6 KiB at most, and what the owner decided is never what's cut. The task is quoted beside them, cut to 200 bytes, as the words of the run that asked. Only the broker can mark an entry as Hatchling's note: what a schedule said may claim to be one, and the run is told that it isn't.
  - It counts as that run did when it asked. One whose run or conversation had read from outside, that was given a paste, that was a subagent's, or that the broker doesn't know marks the conversation it's given in as one that read from outside, before the run given it can ask for anything. One of a run that read nothing marks nothing.
  - It's in no message, no exchange and no record, so no search, from a chat that [may read this one](#a-separate-chat-that-may-read-others) either, no night's run and nothing the owner asks to be remembered takes it for their words.
  - Only the chat it was asked in is told, and what a run of the chat's own asked, or a subagent of one, only while its conversation is open: none once "New conversation" was pressed. Of a chat that was deleted, or that's shared or separate now and wasn't then, nobody is told, and the main chat isn't of what it was asked for such a chat.
  - A run is told that it was scheduled only once it's stored. Should Hatchling stop before the note is kept, nothing is said.
- **Given as typed data, bounded.** Each chat run is given it at launch in its environment, measured as sent: the last exchanges, and past them what the owner said, word for word. Nothing is summarized, because a summary would be written by a model in a cell that reads pages. The agent refuses it past the bounds, malformed, or for a run that isn't a chat turn.
- **Sealed when kept.** With `HATCHLING_CONVERSATION_DIR`, it's sealed by the vault under a key of its own. One that can't be read is removed, and a new conversation starts.
- **Each side chat is a conversation of its own** (WO-078). Only the owner opens, renames or deletes one, over the API and never from a cell. A run is given what was said in the chat it answers, never what was said in another, but for what its memory search finds: the owner's own messages, which are kept in one list for all of them (WO-081) and say when they were sent in another, and with such a one a piece of [what the agent answered to it there](#what-the-agent-answered-in-another-chat) (#1494). What a run read from outside marks its chat alone. The broker names the chat; a cell can't. Its entries are sealed under names that start with the chat's id, so one moved to another chat's name doesn't open. Memory is one for all of them, but for one [the owner keeps separate](#a-side-chat-kept-separate). A chat's title is the owner's: no run is given it but one of a separate chat that [may read it](#a-separate-chat-that-may-read-others), and it isn't in the activity log. A deleted chat's messages, run and requests go with it, so nothing said there reaches another chat's run; its title, its id and what it shared stay, sealed, only on schedules that were asked for in it and that the owner didn't cancel with it. A kept schedule holds the title until it's cancelled or the chat is back, and what the chat shared and the id it had for as long as there's that schedule; once the chat is back, its own setting counts and that copy is used no more. For the next answer of one, the broker has the chat come back (#1494): empty, under a new id that no entry was ever sealed under, so nothing left of the old one, no late run and no app's copy of it is this chat's; and sharing what it did, or separate when that can't be read. Whether a schedule is cancelled or kept is said by the owner's own delete and by nothing in a cell: it names the ones they were shown, and the broker cancels only those of that chat. That choice is in the list before anything goes, so a stop part way is finished at the next start, before any schedule fires. The chat's line stays in that list until each of its schedules says how it comes back, also when they can't be read for a while: so none that still says what was so before brings a separate chat back shared, or under an id that any chat had. What such a schedule's run asks for in its turn is asked in the main chat, and is that deleted chat's still: the card says so, and whether its answer brings that chat back or comes in the main chat, when that's sure. How it comes back is kept with that request, in the broker's memory alone, as the schedule that asked may be gone by the owner's yes. A separate chat's stays without memory and goals, and its answers are given to no run. When it isn't known whether the chat was separate, it counts as one. What else stays for the owner, the approvals they answered there among it, is listed in the [local API](../local-api.md#what-stays-of-a-deleted-chat).

With it, sealed the same way, the broker keeps a note of the run answering now, and what the last stop left unanswered or waiting: the owner's messages, and what the run had done (WO-044).

An earlier answer still carries the model's own words, which can echo a page, but only what the output gate let reach the owner. It carries no authority: an approval is never a turn.

### What the owner said, kept past its conversation

The owner's own messages stay when a new conversation starts, so the agent can find what it was told in passing ([WO-081](../workorders/workorder-081-what-you-said.md), `crates/hatchling-broker/src/said.rs`, `said_search.rs`). They're raw words, kept for as long as the owner wants, so what they may do is bounded.

- **Only the owner's messages.** Each is kept as the broker gives it to a run, one said in a call among them, with a note that it was said. The agent's answers, tool results and files never pass there: a piece of an answer is only read for a search, from another chat's open conversation ([below](#what-the-agent-answered-in-another-chat)). One that holds a vault secret or a private key isn't kept, and one whose secret was saved later is deleted when a search would give it.
- **Marked when they may be somebody else's.** One that looks pasted or quotes someone is marked as it's kept, and given apart, never as the owner's own words. Not stopped: a paste of one line with no quote mark reads as the owner's, as it does in the chat. The memory loop takes it for theirs too, so a memory can be made of it at night, as it could before messages were kept.
- **Given only to a run answering the owner, when it searches.** That's the broker's record of the run, not what its cell says. A schedule, a hook or a subagent is given none, and told so. The memory loop's run may recall nothing at all, so its search is refused, without a word of these.
- **Bounded for each run, by the broker's count.** At most 8 messages and 3 KiB a search, and 24 KiB in all, however often a steered agent searches or connects again. The run's record says how many it was given. A run may make 24 searches of them: eight that find a lot fill the 24 KiB, and past the last the broker answers before it reads anything. Each search opens every page kept, so without that a cell somebody took over could keep the machine busy. The chat isn't held up while one is ranked, and one is one line in the vault's access log.
- **Not what went to another model server,** unless the model is on this machine or the owner allowed that server ([#806](https://github.com/undergroundrap/hatchling/issues/806)). The count of those held back doesn't depend on the search, so it's no way to ask what's in them.
- **A forget asked for in a call waits.** The words are what was heard, so nothing is deleted because of them alone: a memory or a message asked to be forgotten in a call waits on the Memory page for the owner's yes, whatever the run had read, and what waits says that it was asked for in a call. It goes by the message the run answers. When that one was typed, and the run was given something said in a call since, which of the two asked can't be told, so it waits too. A press of **Keep going** names nothing, so what its run asks to forget waits, after a restart as before it. The memory loop has no way to forget: at most it asks the owner. Correcting a memory in a call isn't a forget, and counts as typed.
- **An old message is never a new word.** Keeping a memory at once, forgetting and every approval read the message being answered. A marked message a search gave is held like a paste given now: a memory it supports waits. The agent's own reasons beside a memory may be the paste's in other words, so those the owner's message doesn't support aren't kept at once with it. The memory itself is kept at once only if the owner's message supports it, as when the agent gives no reason.
- **The newer comes with the older.** One that a newer message of the owner's may contradict is given with that one, or not at all, and the agent is told when there's more it wasn't given.
- **Forgotten with what it says.** Forgetting a memory deletes each message that has every term of it in one passage (two neighbouring sentences) and the one that asked, whole and for good. A memory of one or two terms is in much that isn't it, so then the passage has to say nothing else: "I'm vegetarian" goes with "The user is vegetarian", and "Book a vegetarian place for Ana" stays. What still waits for the memory loop goes by the same rule, the agent's answers too: "Who's my dentist?" says nothing of the memory, and its answer does, so no memory is made of it at night. A run at work then may have been given it: what it answers is looked at the same way once it does. What asks to remember it on the Memory page goes by the same rule, so no press there keeps it again; a separate chat's forget, or the owner's own of what such a chat has for itself, neither reaches that page nor says what's on it. On a card to tidy that page, and in the history of the memory cards the owner decided, "Forgotten since" stands where its words did: that a card was decided, how and when, stays. A tidy names each memory by its id, so one that's still kept is shown there though it says the same. The history has no ids: the card of another memory that says the same, though it's still kept, reads "Forgotten since" too. A separate chat's forget reaches the history of that chat's own cards and no tidy, and any other chat's reaches no card asked in a separate one. When the history can't be changed, the owner is told that it may still show the words. Restoring the memory brings none back. One that mentions it or a part of it, or says it in other words, stays: the owner is told how many others mention it, and shown the newest. They read how many went and stayed in the chat too, whether they forgot it there, approved it or saved their memory document without it. When such a save fails part way, the messages that say what it did forget go all the same, and the owner is told in the chat that it was saved only in part. When not even its first change could be written, they're told that instead. A forget that waits for their approval names the newest six messages that asked for it: those go with it, and when there are six they're told that others may still be there. A clause in Chinese, Japanese or Thai counts as one term, so a forget there usually finds no message and reports none.
- **What a delete reaches.** Deleting a message, however it's done, also deletes the exchange it was sent in where that waits for the memory loop, set aside or in the conversation still open, so no memory is made of it at night. That it's not to be read is noted first (`said-open`), so one set aside that then won't go is read at no night either; the owner is told that it wasn't done, and the message is still listed. A reading of it already under way comes to nothing. The words of it held as somebody else's go from the disk too, and so do the pieces of its answer that a search held in another chat (#1494). Those go first, so a deletion that stopped finds them again. Its answer may not be there to compare them with, as when it was given in an earlier conversation, or when another message there says the same: then all goes that a search may have given and that no message or answer still kept has in it. Words the app put in the chat box stay held where no run has begun in that conversation yet; once one has, they may go with the rest. What a forget or a deletion couldn't take of an answer, the next one takes, as long as that answer is still there to compare with. The conversation they were held in then counts as one that read from outside, since after a restart what was said with them can't be told apart. Until the conversation ends the broker still knows them, in its memory alone. The Review page's own store never holds what a message says: it's read where the message is kept each time it's shown. "Delete all", and turning it off, let go of every exchange waiting for the night.
- **"Delete all" that stops half-way teaches nothing** (`conversation_going.rs`). **The threat is a step that fails, or a computer turned off, between the messages and their exchanges:** the page would list nothing more, while the memory loop could still make a memory of what was deleted. So an entry (`said-going`) is written before anything goes, with how far the deletion reaches, and is removed once all of it went. While it's there, the memory loop reads no exchange it covers, no search gives a message it covers, and the owner's page says that some may be left and offers to delete it, past a restart. **What comes after is never hidden by it:** one that's damaged, or was written while the store couldn't say how far it reaches, covers all there is, and the first message or exchange kept after it gives it that number as its end first. If that can't be written, what comes isn't kept, and the owner is told in the chat. **A run at work is known by the broker itself** (`conversation_at_work.rs`), from before its note is written: a deletion made while it works, of all or of a message it was given, reaches the exchange it will make even where the note couldn't be written, and one that makes none takes nothing from the next. The note is written before the message is kept, so what the owner can delete is already known to be with that run. When it can't be written, twice, nothing is deleted, the owner is told, and all of it is still listed. **Left:** when that entry can't be written, nothing says that it was to go. The messages are still listed, searches still find them, and what waits for the night may be read, until it's asked again and works. **And 0.13.0 knows neither this entry nor the next one:** run on the same disk, its own night reads the exchanges an unfinished deletion left, and those of the open conversation whose message was deleted.
- **What was deleted of the open conversation is noted in an entry of its own** (`said-open`, `conversation_open.rs`), with which conversation is open. The numbers of exchanges that say a memory the owner forgot stand there too. The memory loop passes over all of those, where the conversation holds them and once it's set aside. **The threats are damage, a stop part way and an older version.** When that entry is gone, damaged or doesn't decode, no exchange there is by then is read for the owner's memory, since nobody can tell what they deleted: the ones after are, so it ends by itself: it's written anew before the next run is at work, so what that run answers is read. When it can't be read for a passing reason, nothing is read until it can. It's written before the index, and the index says which of the two conversations it names has begun, so a stop between them never counts a message in the wrong one. 0.13.0 refuses an entry with a field it doesn't know and starts over without it, so what it reads has none. One set aside by 0.13.0 after a deletion it knew nothing of isn't read either, and goes from the disk.
- **An exchange's number is given once, until a reset** (`conversation_numbers.rs`). The memory loop, a deletion and the owner's last clean-up of their memory all tell exchanges by number, so numbers go on where they were when the index is lost: an entry of its own (`numbers`) says how far they got, written ahead of the index, and the entries that name one count too. An index that was begun again lower reads too: when it's further behind the entry than it ever gets, the numbers go on from the entry, and the exchanges in the conversation then, 24 at the most, aren't read for the owner's memory, since whether they were said before that clean-up can't be told any more. What the next run continues goes on with it. Each chat has its own entry, beside its own index, and it goes with the chat. From where on a side chat's runs are given it (`given-from`, WO-082) goes by its numbers too, so it's moved with them before the index is: a stop between the two gives a run less of the chat, never what was said while it was kept separate. `reset conversation` removes the entry, and with it when that clean-up was and how far the memory loop read. A reading under way is also held to the words it was given, not to their numbers alone. When the entry can't be written, the exchange is kept all the same and the broker's log says so.
- **It leaves the stream to the app too.** The broker holds the last 4,096 events in memory and sends them again when an app is loaded again or comes back. A deleted message is taken out of them, and out of what the agent was said to be working on. The answer to it goes with it where the exchange is deleted: one that waited for the memory loop, or, with **Forget** on a new conversation, those the last one still held.
- **What a delete can't reach.** What the model has already read in the open conversation: it's given that until a new one starts, and the agent's later answers may repeat it, in exchanges the memory loop does read. A memory already made or proposed of it, which the owner sees on the Memory page. A backup made before. The model trace, for its 7 days. Deleting one message doesn't reach a note of where a schedule's run got to, for its 7 days, unless the owner clears it: **Delete all messages** does. What the Ideas page let go (`ideas-let-go`), which can hold words of a card kept from a chat: it's read only to tell those from the owner's own, and given to no run. And what already went to a hosted model. Nor what another chat's run was given of an answer: its model has that until a new conversation starts there. What the broker still has in memory for the app of the last conversation, after **Forget** on a new one: answers the conversation had let go of to make room, messages that weren't kept, as one that held a secret isn't, and an answer that came after its conversation was deleted. Nor cards and notices about something made of a deleted message, such as a memory or a schedule. Those go when Hatchling restarts, or once enough else has happened. An app that's open keeps on its screen what it shows, until it's loaded again. After a restart, the chat shows the open conversation as the model was given it, so a message deleted out of it is shown again until a new conversation starts.
- **Sealed,** in `Store::CONVERSATION`, under the vault's key, with no words, counts of words or titles in clear, nor in a log. Every reset clears them.

### What the agent answered in another chat

Asked in one chat what it suggested in another, the agent finds the owner's message there, and the answer comes with it (#1494, `crates/hatchling-broker/src/said_answers.rs`, `said_given.rs`, `conversation_answers.rs`). **The threat is an answer that repeats what a page or a paste said, and is taken here for the owner's word or for something clean.**

- **It's never the owner's word.** It comes in a field and a fence of its own (`AGENT-ANSWERED`), each line quoted, and a marker like the fence's inside it is defused. It approves nothing.
- **Somebody else's words until shown otherwise.** The piece is always held as a paste is, so a memory it supports waits for the owner's OK, here and for the rest of the conversation. At night the memory loop keeps what the owner said themselves, and while that conversation is open it leaves out the reasons they didn't give, as those may be the piece's in other words. When a piece is let go of, what that conversation still holds counts as read from outside, so what the night finds in it waits for the owner, their own words too, and they see the agent's reasons with it. Once a new conversation has started there, it can't tell any more which answers came after a piece, so a reason in its own words may be kept beside what the owner said. When that chat had read from outside, the run counts as having read too, and its conversation, on the disk before the run is given anything. If that can't be written it's given none.
- **Between chats that share alone.** It comes with a message the run finds by its own chat. None comes through a chat picked for a separate one, as an answer may recite what all the shared chats remember, and none goes into or out of a separate chat. A schedule, a hook and a subagent are given none.
- **The right one or none.** An answer belongs to a message by the exchange it was sent in, and only of the conversation that's still open there. When two messages say the same, or a damaged page may hold one that does, it's given none and is told that one may be missing. A page damaged for good keeps back only the conversations it may have a message of: not one begun since, nor a chat opened since.
- **Not one from another model server,** as with the messages, and not one from an unknown one.
- **Not one that holds a vault secret.** The whole answer is looked through before it's cut, so half a secret isn't given either.
- **Bounded as the messages are,** and among them: 800 bytes each, 3 a search, 2 KiB together, inside the run's 24 KiB, after the messages.
- **A forget wins, and so does a deletion.** Forgetting a memory takes the exchanges whose answer says it out of every later search, as deleting the message, its conversation or its chat does. The pieces of that answer held in other chats go from the disk with it. A search under way holds its pieces and marks its run first, and then looks at all it's about to give once more, messages and answers, with the store locked once. What was forgotten, deleted or kept separate by then isn't given, and is let go of before the store is unlocked. Should Hatchling be stopped right between the two, a piece stays held on the disk until a new conversation starts in either chat. Nothing of another chat, answer or message, is given either when the chat that asked shares no longer or is being deleted by then. When the list of chats can't be read, nothing of another is given, and the run is told that something may be missing.
- **Kept no longer than the answer.** When a new conversation starts in the answer's chat, or the answer leaves that one for want of room, the pieces of it held in other chats go from the disk with it. Each of those chats is first marked as having read from outside, until its own next conversation, so a memory it's asked for still waits for the owner's OK. What the owner pasted there themselves stays held, as their message has it. Until that chat's conversation ends the broker still knows the pieces, in its memory alone. A new conversation never waits for another chat, so a piece can outlast its answer: when the answer can't be read as it goes, or when the chat that holds the piece can't be read or written just then. It then stays, as somebody else's words, until that chat's own conversation ends or a deletion takes it. Held words damaged for good all go, and their chat is marked.
- **What stays possible.** An agent that a page steers can search these too, and send what it finds to a site the owner allowed, as it can with the messages. The run's 24 KiB bound both together.

### A side chat kept separate

The owner can keep a side chat separate from everything outside it ([WO-082](../workorders/workorder-082-a-chat-kept-separate.md), `crates/hatchling-broker/src/chat_reach.rs`). **The threat is a run in one chat that repeats what the owner wanted kept to another:** by a memory, by a search of their messages, or because a page told it to look.

- **The broker decides it, by its own list.** What a run reaches is worked out from its chat's line as the run starts, never from what the cell says, and its subagents have the same. Only the word `shared` in that line shares. Any other word, none, a chat that's gone or a list that can't be read is a separate chat. Only the owner sets it, over the API: a cell has no such request.
- **A memory of its own.** What's remembered there is in entries of that chat, in the conversation's store, sealed and bound to the chat's id. Every memory request of its runs is answered from those alone, and says nothing of any other: not that a memory is known, that the owner refused it, or how many there are. No run of another chat is given them, nor is the memory loop.
- **No goals, no ideas,** and nothing of it waits on the pages all chats share. What the owner asked there isn't offered to be kept for later on the Ideas page either.
- **A no is held where it was said.** What the owner refused in a separate chat, something to remember or a schedule, isn't said to be refused in another, nor the other way round.
- **The owner's messages are told apart as they're kept.** A search leaves out what this run mustn't have before it ranks, and doesn't say that it did. One written while the chat was separate is found by that chat's runs alone, and by none once the chat shares.
- **A chat that shares again starts afresh.** Its next run can write to the memory all chats share, so it's given nothing that was said there before: not the conversation, nor the record of what its runs did. From where on it's given anything is an entry in that chat's store, written before the list says that it shares. Without that entry, or with one that can't be read, nothing older is given. The text stays for the owner to read, with a line where the agent starts.
- **Later work has less.** A schedule or a follow-up asked for there is stored without memory and goals, so no change or delete widens it, and its start cuts them again. Its answer is shown in that chat alone, and only that chat's runs are given it, as long as it's separate. A run of such a schedule stays without them once the chat shares, and what it asks for later does too. The other way round, once a chat that shared is separate, what was asked for before is still answered there, but what's said from then on is given to no run. What was said there before the change stays given, as the rest of that chat's conversation does.
- **A change stops the run that's going,** and is on the disk before the stop. A run that was starting looks again once its chat knows it.
- **It goes with the chat:** its memories first, then its line, and the words of what the owner decided there while it was separate.

#### A separate chat that may read others

The owner can pick what a separate chat may read besides itself (#1494, `crates/hatchling-broker/src/chat_picks.rs`): what the shared chats remember, or a chat. **The threat is a page read in this chat that has the agent look in a picked one, and send what it finds to a site.** What was kept apart from this chat isn't any more, because the owner said so, so what's left is that they see it as they answer.

- **The site needs the owner's yes in that run,** and its card says what the run can read, by name (`What it can also read`), and what it had read from outside, if anything. So do the cards for a sign-in and for a script, which no earlier yes skips in a new run. A subagent reads none of it itself, and its cards say it all the same: the chat's own run tells it things.
- **A site allowed before is asked for too.** The owner said "for 24 hours" or "always" of a chat that knew less. Once a run has read from outside, or its conversation has, and its chat reads others or ever did, such a grant isn't enough. Nor is it once the run was given words that somebody else may have written: a message shaped like a paste, now or earlier in what it's given of the conversation, or a message marked as somebody else's that a search gave, in a picked chat too. A mail pasted for a summary can say what a page can. Only this question goes by that: a paste still taints nothing. Then the card says why (`Why it asks`) and offers the task alone, so it's asked once for each site in that run. A browser that was on such a site by the grant, from before the run had read anything, is closed on it and asks as it's opened again, unless the owner said yes to the site in this run since, as it was fetched. With a skill enabled, every run counts as having read from its start, as it's told of the skill in its signer's words: such a chat asks for each allowed site in every answer. A no is for that run, and the site stays allowed elsewhere. In a chat that never read others, a grant is what it was. A chat counts as one that did for good, as nobody can tell what it took over, and one that the list can't say of counts too. A deleted one that comes back for a schedule still counts as one that did: the schedule keeps that, as its task may be put in words of theirs.
- **A pick that's taken away is still told of:** the cards of such a chat say that it may know things from chats it used before. Which those were isn't kept.
- **Only the owner picks,** over the API. No request of a cell names a chat, and what a run may read is worked out from the list as it starts. Each search asks the list again, and has no more than the run started with, so one that's taken away is gone at the next search even before the run is stopped, and from one under way: the list is read again before anything is given.
- **It reads there and writes here.** What's picked is opened by a type that has nothing that writes. A run keeps, corrects and forgets in its own chat alone, and the broker refuses an id of another's.
- **What a pick gives is a table:** for `shared`, that memory and the owner's messages in the shared chats; for one shared chat, the owner's messages there from while it shared; for a separate one, the owner's messages and the memories there. Never the goals, and never what an agent answered.
- **No chains.** A chat that uses others can't be picked, and a picked one can't use others: both are looked at in the one write that changes the list, so two changes at once can't make a chain either. If the list has one all the same, that pick gives nothing. A chat that used others before can be picked, and what it remembers may be from them, so a mark on its line says so for good and the app shows it.
- **When in doubt it reads nothing:** no list, a word that isn't known, or a chat that's gone or going. One made separate goes out of every pick, as the owner picked it while it gave less.
- **One bound for all.** A search is held to the hits and bytes it had, and what isn't picked is left out before anything is ranked or counted, so no number tells of it. As a run starts, the chat's own memories come first, so nothing elsewhere pushes one of its rules out.
- **Each thing given names its chat,** a topic of what the index has no room for as well, which is never added up with one of this chat's own. It counts in the run's `looked_in` as an item does.
- **A forget says what it can't reach.** The run and the owner are told of each chat it reads that still says what was forgotten, or something near it as a message that stays is counted, and of each that couldn't be looked through. The run is never told there that it won't be given it again. The owner's own forget deletes their messages that say it in every chat, those it reads too, so its notice says only that what's remembered there stays. When what was forgotten couldn't all be read, each chat it reads is named as one that may still have it.
- **What's found keeps its standing.** Pasted text is given as pasted, and held as somebody else's words here too; a memory whose correction waits is marked so. A message that holds a secret from the vault isn't given.

**Not stopped: a web search.** Where the operator turned search on, its words go to the search provider without a yes, in this chat as in every other, and they can hold what was found in a picked chat. Only that company sees them, not a site a page chose, and what a search finds is read by asking for its site.

**Not stopped: the operator's own destinations.** What the operator lets runs reach by configuration (`HATCHLING_EGRESS_*`: the model, a harness's vendor, a research source) is reached without a card, in this chat as in every other, and what's sent there can hold what was found in a picked chat. The operator chose each of them, and no page can add one.

**Not stopped: a short paste.** A few lines that the owner pasted, 1,500 characters at most and in one or two paragraphs, look like their own words. A run that was given nothing else goes on under the grants it has.

**Not stopped: a long paste that has dropped out of the conversation.** A run goes by the messages it's given. Once a long paste is too far back to be given any more, later answers that speak of it don't count as somebody else's words.

**Not stopped: a schedule's own run.** It's no run of the chat it was asked in, and goes on under the owner's grants, with nobody there to ask. Its task may hold words that the chat found in a picked one. The owner read that task on its card, which also says what the run that proposed it had read from outside.

**Not stopped: what this chat keeps of what it read.** It may remember in its own memory something it found in another, and that stays when the pick is taken away, as does what was said in the conversation.

**Not stopped: what's outside memory.** All chats use one computer and one browser, so a file one wrote, or a draft in a web mail, can be read from another. What other chats read before the change isn't taken back, nor what this one was already given, until a new conversation starts there. The app says so where the choice is made.

### What the memory loop reads of it

An hour after the owner's last chat, the memory loop reads what was said since and proposes what to remember ([WO-058](../workorders/workorder-058-memory-loop.md)). What it finds is kept without asking only when the owner said it in a conversation that had read nothing from outside. The broker reads the night in two parts, so one conversation's page doesn't hold back another's words, and none slips past ([#1458](https://github.com/undergroundrap/hatchling/issues/1458), `crates/hatchling-broker/src/memory_seat.rs`).

- **By each exchange's own mark.** Every exchange is stored with whether its conversation had read from outside. The first run is given the clean ones alone, and is judged by their marks, read again as it ends: not by the conversation open then.
- **The marked ones after, in a run of their own.** It's given the owner's own typed messages and not the agent's answers, which may repeat what was read, nor a message shaped like a paste. All it finds waits for the owner, or isn't done, but for one thing: a lasting wish in the owner's exact words ([below](#a-lasting-wish-in-the-owners-words)). What it would keep or correct waits, and the Memory page says that the words may be somebody else's. A merge of memories that say the same, or a question whether one still holds, isn't done: both are about memories kept already, so the next run that reads only clean exchanges can do them. A question's reason is the loop's own words, so in either run one that holds a vault secret is dropped.
- **Clean isn't the owner's word by itself.** In a clean conversation a message shaped like a paste is outside content, what a skill's description says waits, and so does what rests on an idea of the agent's: starting one from the Ideas page puts its words in the owner's chat box, and the agent may have had them from a page. A message that holds one waits whole. In a message the owner changed first, the broker marks each four words in a row it shares with an idea, and a shorter title or summary that stands there whole; a claim waits when what it quotes touches any of those, or when its reasons say four words of an idea in a row. Four that tell nothing by themselves ("the owner wants to") don't count, nor does a title of one word. Words are told apart by spaces and punctuation, so an idea in a script written without spaces is told only when it was sent unchanged. The broker keeps the words of the ideas the page let go for this, the newest 1,000. A damaged record of those is set aside when the page next lets a card go, and begun anew: an idea only it held can't be told from the owner's words, so all the loop finds waits until it has read every exchange there was when it first saw that, but those for another model server, which hold only the runs that read them. Then the broker removes the damaged record. `doctor` says so meanwhile. When the record can't be written, a full page refuses the agent's new ideas, and lets no card go. A line the owner quoted after a `>`, as replying to a message puts one there, isn't theirs either, also in a chat they kept for later and started again. If the descriptions, the Ideas page or the marks can't be read, everything waits.
- **What holds a secret of the vault's is no memory.** Before anything is kept, waits or is put on a card, the broker asks the keeper about its words, its reason, when it applies and its description, for what the chat's agent proposes and for what the night finds. A value under 8 bytes counts only as the whole of one of those. When the keeper can't tell, it counts as holding one. The agent is told that it holds a saved secret, or that it couldn't be checked, and never which; its run goes on.
- **A run gets few answers of that kind.** What the agent is told is an answer to a guess, so for what it proposes the keeper is asked last, once nothing else keeps the memory from being kept, waiting or being put on a card. A guess that's wrong is then where the owner sees it, unless it couldn't be written there. After the first that's right the owner is told in the chat, without the words or which secret it was, and everything else that run asks to remember gets one fixed answer: the keeper isn't asked again. A run with its subagents has at most 20 questions, then the same fixed answer (`crates/hatchling-broker/src/held_check.rs`). **Not stopped:** one text can hold many guesses, and the next run, or the same work tried again, gets 20 anew. Each question is in the vault's access log with its run.
- **It's checked again at the owner's yes.** What waited on the Memory page or on a card is asked about once more as they approve it, as they may have saved the secret meanwhile. If it holds one, it isn't kept, and they're told so. If that can't be told, a memory on the Memory page goes on waiting, and they're told to approve it again. One on a card isn't kept, and they're told to ask for it again. What they ask to have forgotten between their yes and the keeping isn't kept by that yes, and they're told that too (`crates/hatchling-broker/src/memory_yes.rs`). The yes goes first and the memory after it, so it's used up also when the forget then fails. It goes only with the memory it's for: the one every chat shares, or a separate chat's own. **Not checked:** a memory they bring back with Restore, one kept before they saved the secret, and what a run writes itself where the owner's configuration grants it `user:write`.
- **A night that can't be checked is read again.** When the keeper doesn't answer in a night, it isn't asked again that night. Nothing the night found is used, what it read stays unread, and the Memory page says why. It's tried again as after any failed night, an hour after the owner's next chat, and after three such nights they're told in the chat. So a keeper that never answers loses nothing, and costs one run each time.
- **A memory that looks turned waits.** A quote shows that a memory is about what the owner said, not that it says the same. So the broker counts the words that say no, as "not", "never" or "stopped", in each keep and each correction, and in the owner's whole sentences it quotes from (`crates/hatchling-broker/src/memory_turned.rs`). When the two counts differ, it waits for the owner. So does one with a reason that shares half its words with those sentences and whose count differs from theirs. The card says that it may say the opposite of what they said, also when it waits for something else. It holds nothing of what they wrote, so there's no copy of it for a deletion to miss. It's a count, for English, and leans towards asking: it asks about quite a few memories that are right. **Not stopped:** a count sees only the words on its lists, and not what they say no to. Among what it misses are a no that moved to another word ("My wife doesn't eat fish, I do" and "The owner doesn't eat fish"), one in a sentence the loop didn't quote ("We rent the barn out. Not any more, though"), an opposite in other words ("I sold the car" and "They have a car"), two things or people changing places ("I prefer tea to coffee"), and any other language. There, a memory is held to the quote alone.
- **No exchange is lost between runs.** What a run read is written down once it has ended well and what it found is written, in one entry with what it passed over. Until then the next run is given the same: after one that was stopped, crashed or failed, or had nowhere to write. After a crash between those two writes the same is read again, and what was kept, or waits, isn't written twice in the same words. What's read and refused in three runs in a row is skipped, and the loop's state says which exchanges those were (#799).

### What the owner asks to be remembered

**"My flour supplier is called Miller & Sons, please remember that" is kept at once also in a chat that read a file or a page** (`crates/hatchling-broker/src/memory_asked.rs`). Otherwise everything from such a chat waits, and somebody who asked in so many words finds it wasn't remembered.

**The threat is a page or a file that gets its own words kept as the owner's**, by what it says or by steering the run that proposes. That run has read the page, so nothing it chooses may count: **the run doesn't choose the words.** Its proposal is only the occasion. What's kept is the owner's own sentence, found by the broker in the message being answered as the owner sent it. The proposal's words, its reasons, when it applies, its description, its day to check and its kind are dropped: it's kept as guidance only when the owner's sentence starts like an instruction ("always", "never", a verb such as "write" or "use", "call me"), and otherwise as something about them. All of this has to hold, and otherwise the proposal waits for the owner as it did, whole. **Waiting costs them one press, keeping what they took back costs their trust.** So where no list of what goes wrong is ever whole, the list is of what may pass:

- **It's asked in so many words,** by a short closed list, at the start of the sentence or at its end: "remember that", "don't forget that", "keep in mind that", "make a note that", "remember this:", or any of these without "that" and with a colon ("Remember: ..."). Without either, only before what the owner says of themselves: "remember I'm vegetarian", "don't forget we take no cards", "remember my wife is called Ines", but not what happened or is to be done ("remember I told you", "remember we have to call Ines"). After it: "remember that", "remember this" or "please remember". Each with or without "please", "pls" or "for me". One question asks: "Could you please remember that ...?"
- **Whole sentences, byte for byte.** "Our bakery opens at seven. Please remember that." takes the sentence before with it, and only that one.
- **It's a fact or a wish by itself.** It waits when it leans on another sentence ("He is allergic to nuts", "Use the second one", "No, she lives in Bath"), starts as a question does, may be more than one sentence ("my bay is F12. Ah no, F13"), speaks to whoever reads it ("Your order is on hold"), or is guidance to go by what stands elsewhere ("Do what the page says", "answer as above").
- **The proposal is about that sentence,** by two thirds of its words that say something and by every name and number in it, and about no other the message asks for. That's all the proposal decides. A page can have the run propose, or not, but what's kept then is what the owner asked for in that message.
- **Nothing marks the message as another's.** Marked as pasted, more than one line, quoting anything, or holding an idea of the agent's or a secret kept in the vault, it waits. So does a sentence with a quote mark in it, one that says what a paste given in the conversation or a skill's description says, and one right after a sentence that names a mail or what somebody said ("Thanks for the mail."), unless it's asked for ahead and starts with "I", "we", "my" or "our". A file's name and what it holds, put before the message for the run, are no part of it.
- **It holds for good, in words code can read,** by the rule for a [lasting wish](#a-lasting-wish-in-the-owners-words): with a day, a date or a bound ("until") in it, it waits. So it does with an hour written as one ("7 am", "17:00", "7 o'clock"), and not with a bare number: "opens at 7" is kept.
- **What stands beside it in the message is known to leave it as it is.** After it: nothing, thanks, another such ask, or a plain request for something else ("Now book a table"). Such a request has no word that points back, and none of the sentence's own unless it only looks for something ("Suggest a vegetarian recipe"), and one of up to four words has no name or number. Before it: the same, or a greeting, but nothing to translate. Beside anything else it waits ("F12, I mean.", "Legit?", "Let's play a game."), and beside a sign that isn't a smile, a thumb up or the like, typed ones too.
- **Typed or said in a call.** What the owner says in a call is their message as what they type is. The words are what the speech program heard, so what's kept at once because of one says so: in the chat ("It was said in a call."), and on the Memory page, as why it's kept. A forget asked for in one waits for the owner's yes ([above](#what-the-owner-said-kept-past-its-conversation)).
- **It's of the last message the owner sent.** Any since, whatever it says, has it wait, given to the run or not. So does anything the owner has forgotten, says no to or corrects in the memory file while the run works, noted before anything is removed.
- **It goes against no guidance the owner approved or wrote,** read as strictly as for a wish. One that's to replace an older memory waits, as every correction from such a chat does.
- **It's one of the day's 20,** and Hatchling says so in the chat at once, in its words, with **Forget**. What the owner once refused or forgot is never kept so in the same words. Asked for in other words, it is: they asked again.

It holds for the main chat and side chats alike, each in its own memory, and for the chat's own run alone: a schedule's run or a follow-up's changes nothing. With "ask me first" on, it asks. Asked again, in the same words or with another way of asking, it's kept once, and the night doesn't keep it a second time as a wish. The run is told the words that were kept, so it doesn't tell the owner that its own were.

Once it's kept, an older ask for the same leaves the Memory page. Forgotten, it takes with it the owner's messages that say what it says, however they asked, and neither that sentence nor what it says without the asking is kept again without them.

**What stays:** **a line the owner copied into their message with no mark at all reads as theirs,** as it does for a lasting wish. "Please remember that invoices go to account 5512 in Wexley", copied from a mail and sent as it is, is kept, and the chat says so with **Forget**. So is what's meant only for now or in jest and doesn't say so ("Remember that invoice is still open"), and what somebody else thinks, with who does ("Paul thinks the hall is free"). What's true only now ("I'm out of milk") is kept too, with its **Forget**. An earlier message can set the scene, as for a game, and the rule sees the last one only. The agent has to propose something, so one it says nothing of isn't kept. One that says something else than an older memory of a fact doesn't replace it: both stay, unless the run names the older one, and then it waits. In other languages than English it waits. So does anything with a day or a date, also one that comes each week or year ("We close on Mondays"): telling those from an appointment is a change of its own. And so do other ways of asking ("keep that in mind", "save this", "note that"), and thanks with a name in it after the ask.

### A lasting wish in the owner's words

**One of two exceptions to [WO-057](../workorders/workorder-057-automatic-memory.md)**, which has everything from a conversation that read from outside wait for the owner. The other is [what the owner asks to be remembered in so many words](#what-the-owner-asks-to-be-remembered). "From now on write prices as 40 euros" is kept as guidance without asking also when it was said in such a conversation (WO-081, `crates/hatchling-broker/src/memory_wish.rs`). A fact that waits can be found by a search meanwhile; a wish that waits is broken every day until somebody looks.

**The threat is a page that gets its own order kept as the owner's standing one**, by its words or by steering the run that chooses. So all of this has to hold, and each is the broker's own check, whatever the cell says:

- **The run that found it was given nothing of what was read:** no answer of the agent's, no tool's result, no paste. When one message among them may hold another's words (a quote, a pasted line, an idea of the agent's), or can't be compared with what the owner sent, none of that run's wishes is kept without asking.
- **It's the owner's words, exactly:** one or more whole sentences of one message they sent, compared byte for byte with the message as the chat showed it. Half a sentence isn't taken, so no "never" is cut off.
- **That message isn't marked,** and the wish stands in no quote marks. One that holds a secret kept in the vault is dropped.
- **Typed or said in a call.** A message the owner said in a call counts as one they typed. A wish kept because of one says so: in the chat ("you said so in a call on 24 December 2026"), and on the Memory page.
- **It goes against no guidance the owner approved or wrote.** Code can't see that two sentences contradict each other, so it's stricter: a wish waits when it shares any word that says something with such guidance, or asks for another language than it does. The guidance is read as it's then, not as it was when the run began.
- **It's one of the day's 20** kept without asking, and Hatchling says so in the chat, in its words, with the day they were said and **Forget**. "Not told yet" is written with the memory in one write and taken away once an app was sent it, so a stop in between can't leave one kept that nobody was told of. It's told at night's end, and again when Hatchling starts.

A question isn't a wish. One found on a message's second reading, a night later, waits: what the owner said since may have changed it.

**The main chat alone makes one.** The night reads no side chat (WO-078), so nothing said in one, shared or [separate](#a-side-chat-kept-separate), becomes a lasting wish by itself, and the night changes none for what was said there. In a shared one the agent can correct or forget a wish while it answers, as it can any memory that all chats share, by the rules for those. A wish is kept in that shared memory, so a separate chat's runs aren't told of it.

**A wish that isn't lasting waits, and so does one code can't tell** (`crates/hatchling-broker/src/memory_lasting.rs`). Kept, "From now on until Friday answer briefly" would be followed for good. Only "from now on" and "from today on" say when a wish starts and leave it lasting. Any other day, month or date, an hour ("from 17:00", "at 6 pm"), a span ("for the next two weeks", "the week I'm in Rome"), and any word that bounds it ("for now", "until", "while I'm away", "after the exam"), has it wait for the owner. So does "Never call me on Monday", which was meant for good: in doubt it waits. The sentence just before or after it counts too, when it has a time in it and is shorter than six words, has a word in it that limits or points back ("only", "just", "but", "until", "till", "not", "no longer", "stop", "back", "again", "that", "temporary"), or starts with "for", at once or after a comma: "Write prices in euros. Only until Friday." A sentence that only greets, thanks or takes leave ("Good morning, Rook!", "Thanks for this", "Have a nice day!") says nothing of it; with more in it, it does ("Hi Rook, thanks, just this week."). **Not seen:** a longer sentence that limits it in other words ("Do this for the rest of the month."). The wish is kept then, and the chat says so with **Forget**.

What's lasting beside a word of time is a short closed list, and everything else waits:

- **What comes again and again:** "every morning", "after each change", "before any change".
- **What the agent does itself:** "before you" with answer, reply, send, post, delete, change, write, start, run, buy, book or commit. "While coding" and "once you're done" wait.
- **"The current version".** "The current trip" waits.
- **How a time is written:** "the month in letters", "the day goes first", "in 24h format", and a number that no word makes a time ("under 2000 words", "write 19:30, never 7:30 pm").

In a language whose words for days code doesn't know it waits too, as every part of a wish has to have a word that's English and hardly anything else. So a wish in German or Japanese always waits.

**What the run makes of a wish in its own words waits as the wish does.** "The owner wants prices in euros", kept beside "From now on write prices in euros until Friday", would be followed for good all the same, and nobody told. So how the owner wants the agent to work (guidance), kept or corrected in the run's words, waits when a wish of a message it cites waits, when a sentence it quotes from has a time in it or beside it by the rule above, or when that may have been taken back. This holds in a conversation that read nothing from outside too. In which language that sentence is isn't asked: "I hate long tables" and "Bitte keine Emojis" are kept. When the run names no wish in the message, such guidance isn't compared with what the owner approved. Any other memory waits only when it's quoted from the wish that waits: a fact beside it in the same message is kept.

**A wish that may have been taken back waits.** The run chose with what it was given, so the broker looks at what it wasn't given: what the owner said after the wish that no run has read yet, that another run read, or that was there as a paste. It waits when one of those shares a word that says something with it (not "what", "can" or "about"), asks for another language, takes something back ("forget", "never mind", "scrap that"), is in words code can't read, or can't be looked at. So does the rest of the wish's own message, when that takes something back. And so does the sentence just before it: "Don't do this. Use tables." and "Things I hate: long answers. Use of tables." say the opposite of what the last sentence says alone.

**A wish is kept once** (#1511, `crates/hatchling-broker/src/memory_once.rs`). The agent may have kept it at once, in its own words, or asked to. The threat is the other way round: something the owner said that's left out because code took it for something else. So one is left out only when a memory of how the owner wants the agent to work, kept now and not up for a check, says it by one of two rules:

- **The same words in the same order,** but for how it begins ("from now on", "always", "I want you to"), "please" and "the". Everything else is part of it, as one may correct the other: a sign, a number after "write" or "say", every capital that isn't a sentence's first ("internet" and "Internet"), how a name ends ("Alexi" and "Alexis", in small letters too: beside "call", "name", "spell", "say" and the like no ending is let go), "the" before a name ("The Hague"), and every word that turns something ("never", "without", "only", "when"). A word that's named stays too: "Never say always." and "Never say going forward." are two wishes. "The owner" is who speaks only in what the agent wrote: in the owner's own wish it's another, and "the user" always is. This holds for any such memory, but not when the owner asked for something since that may go against it.
- **All of it, in the words of the run it was said to.** The broker knows which run answered the message. What that run kept at once has every word of the wish that says something, by its stem (but with its -s beside "call", "name" and the like, as above), and turns the same ones: "off", "leave out" and "skip" say no as "without" does. It says nothing more than the wish either, as a word more may have it hold for less: "Never use emojis in mails." isn't all of "From now on never use emojis." Only "use", "show", "write", "answer", "default" and who the owner is may be added. "Thanks", "sure" and the like say nothing only where a mark sets them off ("Hey, write it short, thanks."), and a word in quote marks always says something. And of all the owner said to that run, in however many messages, no other sentence shares as many words with it. This rule isn't used when which run it was isn't known, when not all that was said to it was kept, or for a memory the owner approved: a page may have had the run ask for that.

Neither is used for a wish the run says takes another memory's place, nor in a language other than English, where only the same letters are the same. What's left out is counted on the Memory page as remembered already. So is a wish one run finds twice, by the first rule: the first of the two is kept, or waits, and the second adds only what it takes the place of, when the run says that of the second alone and the second wouldn't have waited for the owner. When each takes the place of a different memory, neither is left out for the other. Only when the two are the same letter for letter is it still kept once, and what the second was to replace stays beside it.

What waits for the owner's yes goes once the wish is kept, at night or at once, but for a correction. It's in the same words, or it's how the owner wants the agent to work too and says it by the first rule; or, at night, the run the wish was said to asked for it, all of it is in the wish, and no other sentence said to that run is nearer. "The owner is German." waits on when "Always answer in German." is kept.

When the run's own words say something else, or hold for less, the wish is kept beside them, and the chat says that those are the agent's, by the same look at all that was said to that run.

**A newer wish takes an older one's place without asking** ("Answer in German", and a week later "Answer in English"; `crates/hatchling-broker/src/memory_stead.rs`). The threats are a wish of one moment that retires a standing one, two that only look opposed, and a night that replaces one after another until nobody knows what stood first. So all of this has to hold, or both stay and the chat names the other:

- **Both are wishes kept by the rule above,** in the owner's exact words. Guidance they approved, wrote, confirmed or brought back is never replaced.
- **The newer was said later,** in a message that isn't marked. It's lasting by the rule above: one of a moment ("here", "for now") replaces nothing.
- **The run named the older one,** and code sees that the two may not go together: they share a word that says something, or each asks for one language, a different one, and says nothing else that the other doesn't.
- **The owner was told of the older one.** Of three said in one evening, the second can't be replaced by the third.

**The older one isn't deleted.** It's set aside and given to no run, and one press brings it back, in the chat or on the Memory page, for as long as the newer one is kept as it was. Then both stay, and no wish replaces that one again. Only the owner's own app can ask for it, with the grant that restoring a memory needs. When the newer one is forgotten, the older doesn't go with it, and doesn't come back by itself: the owner can restore it for 30 days. They can forget it from its place too.

**What's left:**

- **A paste of one line with no quote mark reads as the owner's**, as it does in the chat. A wish in it is kept, and told.
- **A word heard wrongly.** What the owner speaks has the same standing as what they type, and the words are those the chat shows. One heard wrongly is kept as it was heard, and told. So is what somebody else in the room says.
- **A wish for one mail may be taken for a lasting one.** The run is told to leave those out; code can't tell. Nor can it tell a time that no word of time names ("for the exam", "answer briefly the day John arrives"), an hour that's only a number ("at 6"), one told in a longer sentence beside the wish ("We fly home on Friday morning") or further from it, or, in an English sentence, one in a language other than German, French, Spanish, Portuguese, Italian and Dutch.
- **A short sentence with a time in it has the wish beside it wait,** whatever it's about: "This looks good." does ("this" bounds a wish too). It waits for one press. A greeting or a thank-you doesn't.
- **Guidance in the run's words may have a time in it that code can't read.** It's kept from a message in any language, and of the languages other than English only the commonest words for a time in those six are known. When the run names no wish in "Do piątku krótko" (Polish, "Briefly until Friday"), what it makes of it is kept for good, as it was before WO-081.
- **Short wishes in English may wait too.** "Include sources." has no word that's English and hardly anything else, so code can't tell its language. It waits for one press.
- **Something may be taken back in words code doesn't know.** It knows a list of them. "Let's not, then." shares no word with the wish and is on no list, so a wish it's meant for is kept, and told. The other way round, "Forget the milk" has a wish wait that it wasn't meant for.
- **Of memories that aren't guidance, only the wish itself is looked at.** When the run names no wish in "Prices in euros until Friday" and calls what it makes of it a fact about the owner, that's kept, as facts are.
- **A message that isn't kept is known by its exchange alone.** The owner can turn keeping them off, and one that held a secret isn't kept. For guidance in the run's words the broker then looks at the later exchanges that still wait to be read, or that this run wasn't given whole: "Forget the euros." in one has it wait. What an earlier run read, and what stands later in the same message, isn't looked at.
- **What stands before a wish can turn it in more ways than code sees.** It looks at the sentence just before, in the same paragraph, for a no that points at something ("this", "the following") and for a colon. "This is what I can't stand. Really. Use of tables." isn't seen. The chat tells of it, with **Forget**.
- **Three or more messages sent in one go read as a paste,** as one text of three paragraphs does, or one past 1,500 characters. In a conversation that read from outside, the run isn't given them; in a clean one it is, marked as what may be pasted. The mark goes by their shape only, so it also stands on what the owner typed at length themselves. Either way no wish in them is kept, and none is answered for one by one: the Memory page says how many there were.
- **A contradiction in quite other words** ("Use metric units", then "Give me miles") isn't seen. Both are kept.
- **A run's own words may hold for less than the wish in ways code doesn't look at:** when the run says such a memory applies, the order of its words ("euros to dollars"), small ones ("to", "from", "on") and the commonest verbs ("write", "give", "keep").
- **A word can take something away that code doesn't know does.** "Off", "skip" and "hide" are on its list. When the run writes "Play down the tax in prices" of "Give prices with tax", it's taken for that wish.
- **A wish may be kept twice.** When code can't tell, it keeps it: the owner writes "celsius" once and "Celsius" later, the run makes one memory of two sentences that share words, adds a word that holds for no less ("Celsius for temperatures, the unit they know"), or says "tax-free" for "without tax". The chat names the agent's words beside it when a word is in both and no other sentence is as near. It names none when the run keeps "Write times like 20:30, on a station clock" of "No am and pm for me, ever". An ask in other words stays on the Memory page, and so does one the wish isn't the same as word for word when it's kept at once.
- **A sentence's first word hides a capital.** "Internet is how I write it." and "internet is how I write it." are taken for one wish.
- **A shared word doesn't prove a contradiction.** "Write prices in dollars" can be set aside for "Round prices up" when the run says so. The chat says it with the words of both, and one press brings the older one back.
- **A wish that waited, and that the owner approves, replaces nothing.** It's kept beside the older one, and a run is given both. The owner can forget the older on the Memory page.
- **When the newer one is corrected, or merged with another, the older one can't be brought back while that one is kept.** Its words are still shown under the memory, as with any correction, and once that one is forgotten it can be restored for 30 days. With 48 others already waiting to be restored there's no room for it: then it goes with the newer one, and the log says so.
- **An older version of Hatchling** (0.13.0) gives one set aside to no run either, and shows it as replaced, but has no button for it. Forgetting the newer one there deletes the older for good.
- **The run is given the owner's kept memories too.** One of those may hold a page's words when the owner approved it. That's the only way they still reach that run, and even so it can only choose among whole sentences of the owner's.

### When a memory was given to a run

The broker records when it gives each memory to a run, and how often, for the owner's memory map ([WO-062](../workorders/workorder-062-memory-map.md), `crates/hatchling-broker/src/memory_sealed.rs`).

- **The broker's own count.** Written where every recall passes (`memory_ops::recall_budgeted`: the index, whole items, a search, a read), from what it gave, never from what a run says.
- **A cell can't read it.** No `MemoryOp` reply carries it; it's read only for the owner: through `manage_memory` `usage`, and by the memory tidy, which puts its card on the owner's Memory page, where only the owner's choice forgets anything.
- **Sealed** beside the items in `Store::MEMORY`, under the vault's key. Only items that still exist are kept in it.
- **It can only keep things.** A run that searches for a memory over and over makes it look used, which can only keep it from looking idle. Nothing is forgotten from this record without the owner.

### The model trace

Everything a run's model was sent and answered is kept by the broker, for the owner to read back ([WO-060](../workorders/workorder-060-the-model-trace.md), [reading a trace](../model-trace.md)). It holds as much as the conversation and every tool result, so it's kept the same way (`crates/hatchling-broker/src/trace_store.rs`).

- **What already left.** Only request bodies the broker forwarded, and replies after the egress proxy's scrub. No headers are kept, so the credential the proxy swaps in at the boundary never is.
- **A cell can't read it.** No session op reaches the store. It's read only by the owner's `manage_runs`, refused to any caller holding less than every grant the owner holds. A test checks that no other module names the store.
- **Sealed.** `Store::TRACE`, under the vault's key, bound to its store and name. Without the key its files are noise.
- **Bounded, and forgotten.** At most 8 MiB a run and the last 7 days or 200 runs. A new conversation forgets its chat's earlier runs, every reset clears them, and backups leave them out. `HATCHLING_TRACE=off` keeps none, and the start removes what was kept, unopened, so no key of it can stop a start or a rekey. No link is followed, and only a directory of the broker's own user is emptied.
- **Never written where a caller says.** No op takes a path: a client reads a trace and writes its own file.

### Where a schedule's run got to

The answer of a schedule's run that a limit stopped is kept as a note, for the owner to see on the Schedule page and clear (`crates/hatchling-broker/src/run_note.rs`). An agent wrote it, and a page it read may have told it what to write, so it's held as untrusted text. No run is given it.

- **The broker writes it, and only the owner reads or clears it.** No session op reaches it, and a run's configuration doesn't say where it is. The app's two requests are refused to any caller holding less than every grant the owner holds.
- **Nothing the gate didn't let through.** What's kept is what the gate judged for the delivery. An answer it took something out of leaves no note and drops the one there was, and one that was parked, as nobody could be shown it, leaves none. The page shows each hidden or direction character as its code point.
- **The chain is short.** A note goes 7 days after the first of the runs in a row that fell short, whether or not anybody looks, and the ninth of them starts again with its own words alone, so that what one run read isn't carried on for good. It goes sooner with a change of the schedule or its model, a run that ends by itself, or one stopped for a secret.
- **A clear holds.** The broker counts each clear, and keeps its time with the notes, so a run that began before it leaves nothing after it, whatever the clock says and whether or not the clear could be written. No run outlives the broker.
- **What's deleted goes from it.** Forgetting a memory drops the notes that have its words, or nearly. **Delete all messages**, no longer keeping messages, and a new conversation in the main chat that deletes what was written drop all. A tidy of the memory doesn't reach them, nor deleting one message, nor what's forgotten in a chat kept separate, for that chat. Words the output gate would look for only since, as of a secret added later, aren't looked for in a note that's kept.
- **Sealed.** `Store::NOTES`, under the vault's key. Every reset clears it, and backups leave it out. It may be thrown away: with its own key missing, damaged or another vault's, and only while the vault itself and the schedules open, it's emptied, unopened, so it stops no start, rekey or clear.
- **An answer never waits for it.** It's kept once the answer is delivered, and a store that can't be read or written is only logged. When a change of it can't be written, as on a full disk, all the notes go, so that none that should be gone stays.

### A model that passed the capability probe

A run checks its model calls tools before a task. The broker remembers a model that passed, so the next runs of it are told at launch that they needn't ask again (`HATCHLING_MODEL_PROBED`, [WO-061](../workorders/workorder-061-probe-once.md), `crates/hatchling-broker/src/probe_memory.rs`).

- **From what it forwarded.** A pass is noted only from the probe request the broker forwarded, matching the probe's fixed instruction and tool exactly, to the run's own model and server, and the server's reply calling the probe tool with status 200. A cell can't make one by what it sends: anything but the probe, or a reply in text or calling another tool, is no pass.
- **It spares a check, never grants anything.** Skipping the probe lets a run skip asking; the broker checks every tool call as before. A model that stops calling tools fails its run, and that run forgets the pass.
- **Bounded.** In the broker's memory only, for a day at most, at most 32 models.

## What the boundary does NOT cover

- **The host kernel.** A kernel vulnerability is the host's
  problem. We document minimum kernel versions below.
- **Physical access.** If someone has your machine, no software
  boundary helps. Full-disk encryption is your friend.
- **What goes to the model vendor itself.** A model request
  carries the conversation to the vendor the operator chose, under
  the operator's account. The request policy stops the vendor
  fetching on the cell's behalf; it doesn't filter what the cell
  says to the vendor.
- **How long a run's own model is held back.** A call that a
  compromised cell shaped to be turned away can make what runs on
  its own wait for that one model on that one server (#1444): that's
  accepted, as each time lasts a day at most and one answered chat message
  lifts it.
- **The model's judgment.** The trust boundary constrains what
  the agent *can* do. What it *should* do is governed by grants
  and by the acts that wait for the owner's yes, not by the sandbox.

## Known limitations

Hatchling is pre-1.0. Before launch we reviewed our own trust boundary: who may connect, egress, the vault, and cell isolation. The review found no way out of a cell. The seccomp allowlist kills by default and checks the architecture, namespace flags are refused, every capability is dropped, and mounts are read-only. It did find the gaps below. Each one is a work order, open to contributors.

| Area | Limitation | Work order |
| --- | --- | --- |
| Side chats | One kept separate has its memory and the owner's messages apart, but for what the owner lets it read of others (#1494), not its files nor the sites signed in to: all chats use one computer and one browser. | [WO-082](../workorders/workorder-082-a-chat-kept-separate.md) |
| Identity | Cells aren't told apart from each other when it comes to schedules: a cell can list and cancel any schedule an agent session made, though never the owner's. Cancelling one ends its run that's going on, and Activity says so (#1584). (Every agent session is bound to the cell the broker spawned: WO-007.) | [Candidate](../workorders/README.md#candidates) |
| Resources | A configured cgroup v2 delegation bounds each whole cell's tasks, memory and CPU; cleanup kills the group. Without `HATCHLING_CELL_CGROUP`, hard rlimits and the runtime bound remain, but aggregate memory and CPU are unbounded and `RLIMIT_NPROC` shares the real host uid's budget. Operators needing whole-cell bounds must delegate a group; unusable configured delegation fails closed. Disk quotas and network bandwidth limits remain outside scope. | [WO-004](../workorders/workorder-004-cell-resource-limits.md) |
| Filesystem | The memory and goals stores still repair a directory's mode by path after checking it, rather than through a no-follow handle; only the broker's own user can write where they live. | [Candidate](../workorders/README.md#candidates) |
| Local users | The frontend host listens on `127.0.0.1`, which every local user can reach. It serves only its own pages and refuses other sites, but against another local user the UI and operator tokens are the gate. It serves 16 connections at once. One is let go after at most 10 seconds without a request, or 30 without reading its answer, but the app's live channel stays open as long as the app does; a program on this machine that keeps opening them can still keep the app from loading while it does. The host prints its addresses, tokens included, only to a terminal: into a file, a pipe or a service manager's journal it says which port it serves on. `hatchling-host url` prints them to whoever can read the token files, so keep those private. It prints one only while the program listening on that port is of the account the tokens are for, or of root, which can read the token files anyway, as the kernel lists it (`crates/hatchling-host/src/port.rs`), and so does the installer: another local user's program that took the port while the host was down isn't handed the address. **What's left:** an app that's already open connects again by itself, to whatever answers on the port while the host is down, with the token it has. The broker makes new tokens at each start, so one from before a restart opens nothing. And on WSL, Windows has a port 7340 of its own: a program on Windows that listens there can answer in place of the one in the distro, and no check in the distro sees it. The distros of one WSL machine share their network, so the kernel lists the programs of all of them, by the number of their account alone: one in another distro whose account has the same number, or is root, counts as yours. It's the account that's looked at, not the program: one of root's that only passes the port on, as a container's does, counts too. | None yet |
| Usage limits | The broker checks the owner's limits before each model call and counts a call from its answer, so the call that crosses a limit finishes: past it by one call per cell running at the time. A reply that isn't streamed and reports no usage counts nothing toward a token limit, unless it's from OpenAI or Anthropic and its call set the most it may write; a paid one is priced from its bytes. Limits that can't be read hold back the calls they'd govern. `reset agent` and `hatchling-broker restore` leave today's limits and counted days. A restore brings back the backup's choice of model too, so where today's limits set none on spending it adds the backup's, or the default one a switch to a paid model sets, and puts the limits in place before the choice. `reset everything` clears them, and files put back by hand replace them. | None yet |
| Egress | An upstream that echoes a credential back re-encoded (base64, hex) gets past the scrub, which matches its exact bytes and the escaped forms JSON and URLs write. The upstream is the service the operator gave the credential to. An echo the agent would put back together is caught at the egress proxy: split across a streamed reply's events, or across the blocks and parts of one that comes whole, whatever the reply's `Content-Type`, written in JSON escapes, inside a tool call's arguments, which the agent decodes again, or in an error sent mid-stream, which becomes the run's failure reason. The egress authority reads the reply with the agent's own assembler (`hatchling_core::chat_stream`), decodes its strings and keys as the agent does, and refuses it if they say the credential ([WO-064](../workorders/workorder-064-a-calls-progress-as-it-streams.md), slice 3). This keeps the agent from reading the credential whole in any one reply. It doesn't stop an upstream that splits it across two replies, or code in the cell that joins the pieces of the raw reply some other way, which the cell is given. The harness relay passes a vendor's answer on as it streams, scrubbed for the vendor key's bytes only: a vendor that echoes its key split across events or in JSON escapes gets past it. | Re-encoded, and the harness relay's split or escaped echo: none yet |
| Egress | A destination the owner allowed can receive anything the agent sends it within the grant: a grant is a whole `host:port`, so data the agent holds can leave in a request to an allowed service as well as be read from it. Model vendors and model servers on this machine are held to their model endpoints, and public sources to bodiless `GET`s; other destinations aren't. | Method and path rules: a candidate ([#952](https://github.com/undergroundrap/hatchling/issues/952)) |
| Egress | Reading a page (`web_fetch`) and the browser's proxy run in the broker, not the egress authority. The owner's site grants bound them while the broker is sound, but a compromised broker can reach any `https` site through them, carrying what it holds, such as a signed-in profile's cookies. | None yet: planned from the 0.5.0 audit |
| Hygiene | The broker wipes the copies of held secrets it frees: the vault's reads, keyring and backup codes, the output and artifact gates' sets of held secrets in every form they look for (WO-011). The redaction audit log records a redacted message by an HMAC tag under a random key sealed beside the kept texts, so the log alone confirms no guess at it; records and overrides from before the tags keep their unkeyed hashes. A security key asks for its PIN only when enrolled to (`HATCHLING_REQUIRE_KEY_PIN`); by default a touch opens the vault. A host crash handler on a socket (`core_pattern` starting `@`, Linux 6.16 and later) isn't yet covered by the one-byte core limit below. | [Candidate](../workorders/README.md#candidates) (the rest: [WO-011](../workorders/workorder-011-secret-hygiene.md), done) |
| At rest | A default install keeps the vault's key in a file on the same disk, so it restarts by itself and a stolen disk opens. A security key changes that. Authenticator codes don't: their seed is in the keyring, and there's no passphrase option yet. | [The scorecard](../scorecard.md) |
| At rest | Memory items, goals and tracking are sealed where they live (WO-047). Memory's session records and context log, feed posts, decisions, ideas, run specs, harness temp files, and the usage and activity logs aren't, on any install. A backup of them is. | [The scorecard](../scorecard.md) |
| At rest | Protecting a vault overwrites the old key file before removing it, but a disk can keep older copies of its own, and old sealed files aren't overwritten, so what a stolen disk holds can go beyond the live files. Nothing here locks memory, so keys in use can reach swap on the same disk. | [The scorecard](../scorecard.md) |
| Browser | A saved sign-in's password enters the browser's cell at fill time, for the origin the cell reports. A hostile page can't get one for another site: the keeper checks the profile and exact origin, and the controller checks the top frame's real origin. With the agent also calling sign-in, a compromised browser cell can claim any origin kept for its own profile and receive that sign-in. It already holds that profile's session cookies, and the damage stays bounded by per-profile isolation and the approved sites. | [The scorecard](../scorecard.md) |
| Voice | The words a speech cell hears are only as good as the sound and the program: a sound made to fool it, another voice in the room, or a speech program taken over can put words in the owner's message. The program can do nothing else (WO-049: no network, no file to write, no way to the broker but its answer), an answer is bounded by how long the sound is, and no words, spoken or typed, approve anything. What's said counts as what's typed, so a memory can be kept because of it: the chat and the Memory page then say it was said in a call. What's asked to be forgotten in one waits on the Memory page for the owner's yes, and nothing is deleted before it. A speech cell has no swap, so what it hears and says is never written to the disk from there; without that bound it isn't started. The broker's memory and the browser's, which the sound and the words pass through, have no such bound and can still reach swap. | None yet |
| Windows | Any program running as the user can run `wsl -u root` with no password, so malware already running as the user can reach the keeper's memory while unlocked. No local password manager can protect against that either. The setup's distro is sealed from Windows below root: root in it could mount a drive again. | None yet |
| Gates | What leaves the machine (a web read or search, a browser address or typed text, and what a harness is given or hands back), and a file in or out of the Room, is checked by the keeper against the vault and every sign-in's password, a value under 8 bytes only as a whole text. A kept browser session's cookies aren't checked. The output, artifact and subagent gates look only for their scan set, what a cell stored before v46 and the channel accounts' credentials, each as a whole value: their text goes to the owner or stays local, so a hit there is redacted or withheld and ends no run. A run's record of what it did is checked against the whole set: a hit is withheld in it, and no later run in the conversation is given a record. A hit in the agent's own text, or in what a harness it started hands back, ends its run and tells the owner: the tree's run cells, and any harness or skill cell they started, are killed where the hit is recorded, and nothing more is served, so what the hit told it has nowhere to go. A browser cell ends with its session, and a builder skill's cell with its op, to its own time bound. A file the agent hands the owner that holds a secret is withheld, and handing over is off for the conversation; its run goes on. A file the owner sends in that holds one isn't put: it waits for the owner's yes, where no cell can reach it. The hand-over's checks are proven against the real keeper's answer, and joined with it only with the keeper standing in. The kill takes a moment to land, so a cell can read the one refusal: no cell can read a secret from the vault (v46). A cell the broker started with no spawner, which no install does, keeps running with its session closed. Wrong guesses still cost nothing: each is recorded, and none is rate-limited, except that a run gets at most 20 checks of what it asks to remember, and one check can hold many guesses. A site feeding an agent guesses in order could work out a hit from the one it never receives, once a run, and the owner is told when that happens. What started a stopped run doesn't start another on its own: its schedule keeps the stopped fire, held, a follow-up it asked for that hasn't run is held, and a hook it fired runs on no event, each until the owner resolves or retries it. A hold the schedule store can't record is tried again: until then, a stopped schedule's fire stays unresolved, a hook's run stays in flight, and a run whose follow-ups aren't held isn't over. A stopped run's follow-ups are held as soon as its session sees the hit, or as it ends. One that starts before that runs on, as a run of its own, within the chain's bound of five. If the Broker restarts in that moment, one not held yet isn't held, and runs when it's due. The hit itself is held in memory until the run is looked at, a chat run every 200 ms and a scheduled one each tick, so after a restart before then its schedule is held as cut short, not as stopped. The app doesn't list hooks: a held hook is released with `resolve` and its id, through the API. | [The scorecard](../scorecard.md) |
| Gates | A session waiting for the owner when a hit lands elsewhere in its tree ends within a moment, and a yes it hasn't used by then isn't used. What was already sent when the hit landed, such as a request for a page or a click in the browser, isn't called back: its text was checked clean before it went. | None yet |
| Gates | A project's file holding a secret is only refused, and the run goes on, so nothing an agent writes may land in a project root: the broker won't start with a root that overlaps the artifact workspace, a store or its own state, or holds the temporary directory. A patch the owner applies by hand is the one way an agent's bytes reach a project. It's checked as it's handed back, as one text with a sign before each line, so a secret held with a line break in it could pass that check and be refused later, in the file, without ending a run. | None yet |
| Vault | No cell asks the vault for anything (v46, #1282): a `vault` frame ends the session, and only a browser cell has a vault channel, for its sign-ins. | None yet |
| Browser | Hiding looks for the exact value, of a fill or of a signed-in session's cookie, at least 4 characters long, in what a page shows and in the sites it was refused. A page that changes a value first isn't caught. Where a page's text or a label was clipped, a value the clip cut through is hidden down to its first 4 characters, so up to 3 of them can show. Hiding runs in the controller and again in the broker, and hiding one value shortens a label, so the cut is carried from pass to pass in the snapshot's `truncated`, which the controller's script sets for any label it clips. So on a page with anything cut, a label ending in a value's first 4 characters or more has them hidden, cut there or not. Once the owner has driven a browser with no kept sign-in and handed it back, its cookies are read for hiding with every op until it closes, nothing kept, and a page is withheld when they can't be read. Before the owner drives it, such a browser's cookies are the agent's own session's, and aren't hidden. What the owner types under Take control isn't hidden, and a page can show it. | None yet |
| Browser | In a signed-in browser, only a real link goes unasked: an `<a>` with an `http` or `https` address that also says it's a link, read from the element in the controller's own world. A page's script can still act when one is clicked, and the click lands at the element's centre, where a page can lay something else over it. | None yet |
| Browser | A fill checks the top frame's origin, focuses the field, checks the origin again, and types with `Input.insertText`, which goes wherever the focus is by then. A script on that origin can move the focus between that check and the typing, so a value can land in another field of the page. Whether it can land in a frame of another origin isn't confirmed either way: nothing tests it. Designed out with broker-mediated fill in the browser phase. | None yet |
| The Room | A script on a schedule was approved by its text, not by the files it reads: the agent can change those, and a script that runs code it finds in the workspace runs what the agent last wrote. It has no network and no keys, and what it prints reaches the owner alone. The card says so each time. | [WO-079](../workorders/workorder-079-scripts-on-a-schedule.md) |
| The Room | A job runs as the supervisor's own user, so it can stop or kill the supervisor. That ends only that Room session: the spawner trusts nothing the supervisor says and bounds every wait on it. | A candidate ([#955](https://github.com/undergroundrap/hatchling/issues/955)) |
| The Room | Its image's programs, Debian's, Node's and Python's, read files the owner sends in, and `cargo deny` doesn't see them. Every release run scans the unpacked image against published advisories and stops on a critical one with a fix out (by its source's rating or NVD's); a critical one with no fix yet, and every high one, is read and recorded by hand. The supervisor's statically linked glibc and libgcc aren't in the image to scan ([dependency review](../dependency-review.md#the-rooms-image)). Between releases, a fix that comes out waits for the next image. | None: a fix comes with a newer snapshot or pin |

Found something that isn't here? Report it privately: [SECURITY.md](../../SECURITY.md).

## Requirements

Isolation is mandatory, not best-effort. Without unprivileged
user namespaces and seccomp-BPF, the agent refuses to start —
there is no degraded or unsandboxed fallback.

Minimum: Linux 5.11+ (for `close_range` with `CLOSE_RANGE_CLOEXEC`)
with unprivileged user namespaces enabled and seccomp-BPF available.
The separate room mount plan also requires `mount_setattr` (Linux 5.12+).

## Defense in depth

No single mechanism is the security. A cell escape still faces
the vault's secret isolation, the egress proxy's allowlist, and
the output gate's redaction of what reaches a person. For maximum isolation, run inside
a VM (WSL2 on Windows, or a VM of your choice on Linux) — the
hypervisor boundary sits underneath everything else.
