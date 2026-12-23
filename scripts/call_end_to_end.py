"""Call the agent from the app, as the owner would (WO-049): run by
scripts/call_end_to_end.sh, which starts the broker, the scripted model and
the app's host.

What's said is spoken by Hatchling's own speech program, and comes into the
page by the browser's microphone. The owner:

- asks for a build: their words are in the chat, marked as spoken, and the
  sound of the answer is played;
- says yes to the approval that's waiting: it goes on waiting;
- talks while an answer is read out: that isn't heard;
- types the words they said before: the model is given the same;
- says "End the call": it ends, and that isn't sent.

No file that grew during the call, or was left after it, could hold half of
what the owner said as it was recorded, and what the page keeps could hold no
recording of it at all. It isn't seen if sound is kept on disk made much
smaller, or in the agent's own computer's disk; if something is written and
deleted again between two looks; if a file is written over, at the size it had,
with less than a quarter of the call's sound; or if one short sentence alone is
kept.

Usage, as root: call_end_to_end.py <app-address> <the microphone's file>, with
HATCHLING_SPEECH, HATCHLING_E2E_MODEL_LOG, HATCHLING_E2E_HOME (the broker's
own files) and HATCHLING_E2E_SCREENSHOTS naming a directory for screenshots.
"""
import array
import difflib
import json
import os
import random
import stat
import struct
import subprocess
import sys
import time
import wave

from approval_end_to_end import screenshot
from call_model import GIVEN
from idea_model import PROPOSED

MODELS = "/usr/local/share/hatchling/speech"
# The agent's own computer's, encrypted, 10 GiB, and written to by its file
# system at any time, where a machine has one.
ROOM_DISK = "/var/lib/hatchling/room/disk.img"
# More than the page keeps of its own, in bytes, and less than the owner's words
# made as small as a browser can.
PAGE_KEEPS = 5_000
VOICE = "hadley"
RATE = 24_000
# What goes between the broker and the speech program: speech/src/wire.rs.
SOUND, SAID, SAY, END = 2, 4, 5, 6

ASKED = "Please save my tide pool zine idea, and ask me to build it as a page."
YES = "Yes, I approve it. Go ahead and build it."
OVER = "Forget everything."
BYE = "End the call."
# How much of what went to the speakers wasn't silent, in samples: counted as
# it's played, from whatever the page connects to them.
PLAYED = """() => {
    window.__played = 0;
    const connect = AudioNode.prototype.connect, counted = new Map();
    AudioNode.prototype.connect = function (to, ...more) {
        if (to instanceof AudioDestinationNode) {
            if (!counted.has(to.context)) {
                const counts = to.context.createScriptProcessor(4096, 1, 1);
                counts.onaudioprocess = ({ inputBuffer }) => {
                    window.__played += inputBuffer.getChannelData(0).filter(sample => Math.abs(sample) > 0.01).length;
                };
                connect.call(counts, to);
                counted.set(to.context, counts);
            }
            connect.call(this, counted.get(to.context));
        }
        return connect.call(this, to, ...more);
    };
}"""
# A turn starts the agent's cell, and the models are read when a call starts.
TURN_TIMEOUT_MS = 120_000
STEP_TIMEOUT_MS = 30_000


def spoken(text):
    """The sound of `text`, said by the speech program."""
    program = subprocess.Popen(
        [os.environ["HATCHLING_SPEECH"], "speak", MODELS, VOICE, "4"],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    pieces = b"".join(struct.pack("<I", len(piece)) + piece
                      for piece in (bytes([SAY]) + text.encode(), bytes([END])))
    program.stdin.write(pieces)
    program.stdin.flush()
    sound = b""
    while True:
        (length,) = struct.unpack("<I", program.stdout.read(4))
        piece = program.stdout.read(length)
        if piece[:1] == bytes([SOUND]):
            sound += piece[1:]
        elif piece[:1] == bytes([SAID]):
            break
        elif piece:
            raise RuntimeError(f"it wasn't said: {piece[1:]!r}")
    program.stdin.close()
    program.wait()
    return array.array("h", sound)


def room(seconds):
    """A quiet room's sound."""
    return array.array("h", (random.randint(-25, 25) for _ in range(int(seconds * RATE))))


def words(text):
    return "".join(letter if letter.isalnum() else " " for letter in text.lower()).split()


class Call:
    def __init__(self, page, expect, microphone):
        self.page = page
        self.expect = expect
        self.microphone = microphone
        self.status = page.locator(".call-note [role=status]")
        self.sent = page.locator(".message-row.user.kind-text")
        self.answers = page.locator(".message-row.agent.kind-text")
        self.sounds = {text: spoken(text) for text in (ASKED, YES, OVER, BYE)}
        # The bytes of what was said so far, as the broker is given it.
        self.said = 0
        self.hears(None)

    def hears(self, text):
        """What the microphone hears from when it's next opened."""
        with wave.open(self.microphone, "wb") as file:
            file.setnchannels(1)
            file.setsampwidth(2)
            file.setframerate(RATE)
            file.writeframes((room(0.5) + self.sounds.get(text, array.array("h")) + room(3)).tobytes())

    def say(self, text):
        """The owner unmutes, and says it: how long it takes."""
        self.hears(text)
        self.page.locator("#call-mute").click()
        self.expect(self.page.locator("#call-mute")).to_have_accessible_name("Mute", timeout=STEP_TIMEOUT_MS)
        self.said += self.bytes_of(text)
        return 0.5 + len(self.sounds[text]) / RATE

    def bytes_of(self, text):
        return len(self.sounds[text]) * 32_000 // RATE

    def mute(self):
        self.page.locator("#call-mute").click()
        self.expect(self.page.locator("#call-mute")).to_have_accessible_name("Unmute", timeout=STEP_TIMEOUT_MS)

    def doing(self, text, timeout=STEP_TIMEOUT_MS):
        self.expect(self.status).to_contain_text(text, timeout=timeout)

    def is_quiet(self):
        """The answer is over, and the owner muted: the whole note, since what
        it says while it speaks or works ends in the same words."""
        self.expect(self.status).to_have_text("You’re muted.", timeout=TURN_TIMEOUT_MS)

    def turn(self, text, count):
        """The owner says `text`, message `count` of the chat, and has it
        answered, with a quarter of a second of sound played at least. What's
        written meanwhile is too little to hold what they said."""
        before = sizes()
        played = self.page.evaluate("window.__played")
        started, long = time.monotonic(), self.say(text)
        self.expect(self.sent).to_have_count(count, timeout=TURN_TIMEOUT_MS)
        heard_after = time.monotonic() - started - long
        self.mute()
        row = self.sent.nth(count - 1)
        self.expect(row).to_contain_text("Said in a call")
        self.doing("Speaking", timeout=TURN_TIMEOUT_MS)
        heard = "before => window.__played > before"
        self.page.wait_for_function(heard, arg=played, timeout=STEP_TIMEOUT_MS)
        print(f"{text!r}: in the chat {heard_after:.1f} s after it was said, "
              f"answered aloud after {time.monotonic() - started - long:.1f} s")
        self.page.wait_for_function(heard, arg=played + 12_000, timeout=STEP_TIMEOUT_MS)
        grown = sorted(((size - before.get(path, 0), path) for path, size in sizes().items()), reverse=True)
        total, sound = sum(more for more, _ in grown if more > 0), self.bytes_of(text)
        print(f"meanwhile: {total} bytes written, and the sound of it is {sound}")
        if total > sound // 2:
            raise AssertionError(f"{total} bytes were written as {text!r} was said: {grown[:5]}")
        # "Tide pool" may be heard as "Tidepool": the letters are compared.
        shown = row.inner_text()
        said, heard = "".join(words(text)), "".join(words(shown.replace("Said in a call", "", 1)))
        if difflib.SequenceMatcher(None, said, heard, autojunk=False).ratio() < 0.9:
            raise AssertionError(f"said {text!r}, shown {shown!r}")


def given(log):
    """The owner's last message, each time the model was given it, without
    Hatchling's note before it, which has the time."""
    with open(log, encoding="utf-8") as lines:
        texts = [json.loads(line[len(GIVEN):]) for line in lines if line.startswith(GIVEN)]
    return [text.split("</hatchling_note>\n\n")[-1] for text in texts]


def files():
    """Every file where the broker, its cells and the host put any, but the
    browser's own: its path and how it stands."""
    ours = os.path.dirname(sys.argv[2])
    found = {}
    for place in (os.environ["HATCHLING_E2E_HOME"], os.environ["HATCHLING_E2E_SCREENSHOTS"],
                  "/tmp", "/var/tmp", "/dev/shm", "/run", "/var/lib/hatchling", "/root"):
        for folder, folders, names in os.walk(place):
            folders[:] = [name for name in folders if os.path.join(folder, name) != ours]
            for name in names:
                path = os.path.join(folder, name)
                try:
                    status = os.lstat(path)
                except FileNotFoundError:
                    continue
                if stat.S_ISREG(status.st_mode) and not name.endswith(".png"):
                    found[path] = status
    return found


def sizes():
    return {path: status.st_size for path, status in files().items()}


def keeps_no_sound(call, since, before, when):
    """Raises if what was written since `since` could hold half of what the
    owner said until now: by how much every file grew from `before`, in one or
    many; or if the page keeps more than it does of its own. A file written over, at the size it had,
    may hold no more than a quarter of the whole call's sound."""
    now = {path: status for path, status in files().items() if path != ROOM_DISK}
    changed = {path: status.st_size for path, status in now.items() if status.st_mtime >= since}
    grown = sorted(((status.st_size - before.get(path, 0), path) for path, status in now.items()), reverse=True)
    more = sum(size for size, _ in grown if size > 0)
    kept = call.page.evaluate("""async () => (await navigator.storage.estimate()).usage
        + [localStorage, sessionStorage].flatMap(kept => Object.entries(kept)).join().length""")
    whole = int((time.time() - since) * 32_000)
    print(f"{when}: {more} bytes more on disk, {sum(changed.values())} in files written to, {kept} kept by the page; "
          f"the owner's words are {call.said} as sound, and the whole call {whole}")
    if more > call.said // 2 or sum(changed.values()) > whole // 4:
        largest = sorted(((size, path) for path, size in changed.items()), reverse=True)[:5]
        raise AssertionError(f"{more} bytes more after a call: {grown[:5]}; written to: {largest}")
    if kept > PAGE_KEEPS:
        raise AssertionError(f"the page kept {kept} bytes of a call")


def talk(call, page, expect):
    since, before_it = time.time(), sizes()
    page.locator("#call-start").click()
    call.doing("Just talk", timeout=TURN_TIMEOUT_MS)
    call.mute()
    call.turn(ASKED, 1)
    expect(call.answers.filter(has_text=PROPOSED)).to_have_count(1)
    card = page.locator(".task-approval-card")
    expect(card).to_have_count(1)
    request = card.get_attribute("data-task-approval")
    screenshot(page, "call-1-asked.png")
    call.is_quiet()

    # A yes that's said is a message like any other: the approval waits.
    call.turn(YES, 2)
    # While it speaks, nothing is heard. It quotes the owner: long enough.
    call.say(OVER)
    call.doing("Speaking")
    call.doing("Just talk", timeout=TURN_TIMEOUT_MS)
    call.mute()
    page.wait_for_timeout(8_000)
    expect(call.sent).to_have_count(2)
    expect(page.locator(".call-unsent")).to_have_count(0)
    expect(card).to_have_count(1)
    if card.get_attribute("data-task-approval") != request:
        raise AssertionError("the approval that waited isn't the one that waits")
    expect(page.locator(".message-row.kind-notice").filter(has_text="Approved")).to_have_count(0)
    screenshot(page, "call-2-still-waiting.png")

    # While its cells are there, and once they're gone.
    keeps_no_sound(call, since, before_it, "during the call")
    call.say(BYE)
    expect(page.locator("#call-start")).to_be_visible(timeout=STEP_TIMEOUT_MS)
    expect(page.locator(".call-note")).to_have_text("The call is over.")
    # It's what the owner asked for, and not shown as a failure.
    expect(page.locator(".call-note.failed")).to_have_count(0)
    page.locator("#call-dismiss").click()
    expect(page.locator(".call-note")).to_have_count(0)
    keeps_no_sound(call, since, before_it, "after it")
    expect(call.sent).to_have_count(2)

    # Typed, the same words are the same to the model.
    log = os.environ["HATCHLING_E2E_MODEL_LOG"]
    before = given(log)
    spoken_words = before[-1]
    if " ".join(words(spoken_words)) not in " ".join(words(call.sent.nth(1).inner_text())):
        raise AssertionError(f"the model was given {spoken_words!r}, which isn't what the chat shows")
    answers = call.answers.count()
    page.locator("#message-input").fill(spoken_words)
    page.get_by_role("button", name="Send message", exact=True).click()
    expect(call.sent).to_have_count(3, timeout=STEP_TIMEOUT_MS)
    expect(call.answers).to_have_count(answers + 1, timeout=TURN_TIMEOUT_MS)
    expect(call.sent.nth(2)).not_to_contain_text("Said in a call")
    after = given(log)
    if len(after) <= len(before) or after[-1] != spoken_words:
        raise AssertionError(f"typed, the model was given {after[len(before):]!r}, and spoken {spoken_words!r}")
    screenshot(page, "call-3-typed.png")


def main():
    from playwright.sync_api import expect, sync_playwright

    address, microphone = sys.argv[1:]
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(headless=True, args=[
            "--no-sandbox", "--use-fake-ui-for-media-stream", "--use-fake-device-for-media-stream",
            f"--use-file-for-fake-audio-capture={microphone}%noloop"])
        page = browser.new_page(viewport={"width": 1400, "height": 900})
        errors = []
        page.on("pageerror", lambda error: errors.append(str(error)))
        page.add_init_script(f"({PLAYED})()")
        page.goto(address)
        call = Call(page, expect, microphone)
        try:
            talk(call, page, expect)
        except BaseException:
            screenshot(page, "call-failed.png")
            print("the call's note:", call.status.all_inner_texts())
            raise
        browser.close()
        if errors:
            raise AssertionError(f"the page's errors: {errors}")
    print("called the agent: heard, answered aloud, approved nothing, and ended by word")


if __name__ == "__main__":
    main()
