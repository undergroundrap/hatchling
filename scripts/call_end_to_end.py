"""Call the agent from the app, as the owner would (WO-049): run by
scripts/call_end_to_end.sh, which starts the broker, the scripted model and
the app's host.

What's said is spoken by Hatchling's own speech program, and comes into the
page by the browser's microphone. The owner:

- asks for a build: their words are in the chat, marked as spoken, and the
  answer is read out;
- says yes to the approval that's waiting: it goes on waiting;
- talks while an answer is read out: that isn't heard;
- types the words they said before: the model is given the same;
- says "End the call": it ends, and that isn't sent.

Usage, as root: call_end_to_end.py <app-address> <the microphone's file>, with
HATCHLING_SPEECH, HATCHLING_E2E_MODEL_LOG, and HATCHLING_E2E_SCREENSHOTS
naming a directory for screenshots.
"""
import array
import json
import os
import random
import struct
import subprocess
import sys
import time
import wave

from approval_end_to_end import screenshot
from call_model import GIVEN
from idea_model import PROPOSED

MODELS = "/usr/local/share/hatchling/speech"
VOICE = "hadley"
RATE = 24_000
# What goes between the broker and the speech program: speech/src/wire.rs.
SOUND, SAID, SAY, END = 2, 4, 5, 6

ASKED = "Please save my tide pool zine idea, and ask me to build it as a page."
YES = "Yes, I approve it. Go ahead and build it."
OVER = "Forget everything."
BYE = "End the call."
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
        self.expect(self.page.locator("#call-mute")).to_have_text("Mute", timeout=STEP_TIMEOUT_MS)
        return 0.5 + len(self.sounds[text]) / RATE

    def mute(self):
        self.page.locator("#call-mute").click()
        self.expect(self.page.locator("#call-mute")).to_have_text("Unmute", timeout=STEP_TIMEOUT_MS)

    def doing(self, text, timeout=STEP_TIMEOUT_MS):
        self.expect(self.status).to_contain_text(text, timeout=timeout)

    def turn(self, text, count):
        """The owner says `text`, message `count` of the chat, and has it
        answered: the words heard."""
        started, long = time.monotonic(), self.say(text)
        self.expect(self.sent).to_have_count(count, timeout=TURN_TIMEOUT_MS)
        heard_after = time.monotonic() - started - long
        self.mute()
        row = self.sent.nth(count - 1)
        self.expect(row).to_contain_text("Said in a call")
        self.doing("Speaking", timeout=TURN_TIMEOUT_MS)
        print(f"{text!r}: in the chat {heard_after:.1f} s after it was said, "
              f"answered aloud after {time.monotonic() - started - long:.1f} s")
        shown = row.inner_text()
        missing = [word for word in words(text) if word not in words(shown)]
        if len(missing) > 1:
            raise AssertionError(f"said {text!r}, shown {shown!r}")


def given(log):
    """The owner's last message, each time the model was given it, without
    Hatchling's note before it, which has the time."""
    with open(log, encoding="utf-8") as lines:
        texts = [json.loads(line[len(GIVEN):]) for line in lines if line.startswith(GIVEN)]
    return [text.split("</hatchling_note>\n\n")[-1] for text in texts]


def talk(call, page, expect):
    page.locator("#call-start").click()
    call.doing("Just talk", timeout=TURN_TIMEOUT_MS)
    call.mute()
    call.turn(ASKED, 1)
    expect(call.answers.filter(has_text=PROPOSED)).to_have_count(1)
    card = page.locator(".task-approval-card")
    expect(card).to_have_count(1)
    request = card.get_attribute("data-task-approval")
    screenshot(page, "call-1-asked.png")
    call.doing("You’re muted", timeout=TURN_TIMEOUT_MS)

    # A yes that's said is a message like any other: the approval waits.
    call.turn(YES, 2)
    # While it speaks, nothing is heard. It quotes the owner: long enough.
    call.say(OVER)
    call.doing("Speaking")
    call.doing("Just talk", timeout=TURN_TIMEOUT_MS)
    call.mute()
    page.wait_for_timeout(8_000)
    expect(call.sent).to_have_count(2)
    expect(card).to_have_count(1)
    if card.get_attribute("data-task-approval") != request:
        raise AssertionError("the approval that waited isn't the one that waits")
    expect(page.locator(".message-row.kind-notice").filter(has_text="Approved")).to_have_count(0)
    screenshot(page, "call-2-still-waiting.png")

    call.say(BYE)
    expect(page.locator("#call-start")).to_be_visible(timeout=STEP_TIMEOUT_MS)
    expect(page.locator(".call-note")).to_have_text("The call is over.")
    page.locator("#call-dismiss").click()
    expect(page.locator(".call-note")).to_have_count(0)
    expect(call.sent).to_have_count(2)

    # Typed, the same words are the same to the model.
    log = os.environ["HATCHLING_E2E_MODEL_LOG"]
    before = given(log)
    spoken_words = before[-1]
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
