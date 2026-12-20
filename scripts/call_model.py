"""A scripted stand-in for a model, for the call's end-to-end test (WO-049).

Usage: python3 scripts/call_model.py [port]   (default 18093)

Asked about a tide pool, it saves the idea and asks the owner to approve
building it, as scripts/idea_model.py does. Anything else it answers as
scripts/turns_model.py does, with the owner's earlier words as it was given
them. What the owner's last message held goes to stderr, a JSON line each: a
spoken one and a typed one can be held against each other.

Nothing here is a model.
"""
import json
import sys
from http.server import ThreadingHTTPServer

import idea_model
import turns_model

ABOUT = "tidepool"
GIVEN = "given: "


def asked(messages):
    """The owner's last message, as the model is given it."""
    owner = [message.get("content") for message in messages if message.get("role") == "user"]
    return turns_model.text(owner[-1]) if owner else ""


def next_message(messages):
    """What the model says next, given the conversation so far."""
    if ABOUT in asked(messages).lower().replace(" ", ""):
        return idea_model.next_message(messages)
    return turns_model.answer(messages)


class Handler(idea_model.Handler):
    def next_message(self, messages):
        sys.stderr.write(GIVEN + json.dumps(asked(messages)) + "\n")
        sys.stderr.flush()
        return next_message(messages)


if __name__ == "__main__":
    port = int(sys.argv[1]) if len(sys.argv) > 1 else 18093
    ThreadingHTTPServer(("127.0.0.1", port), Handler).serve_forever()
