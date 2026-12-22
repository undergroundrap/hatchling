"""Tests for the scripted model of the call's end-to-end test."""
import unittest

import call_model
import idea_model


def owner(text):
    return {"role": "user", "content": text}


class CallModelTests(unittest.TestCase):
    def test_a_tide_pool_is_saved_as_an_idea_however_it_is_written(self):
        for text in ("Save my tide pool zine idea.", "save my Tide Pool zine", "save my Tidepool zine"):
            message = call_model.next_message([owner(text)])
            self.assertEqual(message["tool_calls"][0]["function"]["name"], "idea_capture")

    def test_anything_after_it_is_answered_with_the_owners_words(self):
        messages = [owner("Save my tide pool idea."),
                    {"role": "assistant", "content": idea_model.PROPOSED}, owner("Yes, build it.")]
        self.assertEqual(call_model.asked(messages), "Yes, build it.")
        self.assertIn("Save my tide pool idea.", call_model.next_message(messages)["content"])

    def test_no_words_are_none(self):
        self.assertEqual(call_model.asked([]), "")


if __name__ == "__main__":
    unittest.main()
