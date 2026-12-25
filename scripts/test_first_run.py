"""docs/examples/first-run.py tells the agent's answer from Hatchling's own
messages: a notice doesn't end the wait (#1459), a run that failed does.

    python3 -m unittest discover -s scripts -p 'test_first_run.py' -v
"""
import contextlib
import importlib.util
import io
from pathlib import Path
import sys
import unittest

EXAMPLES = Path(__file__).resolve().parent.parent / 'docs' / 'examples'
sys.path.insert(0, str(EXAMPLES))
SPEC = importlib.util.spec_from_file_location('first_run', EXAMPLES / 'first-run.py')
FIRST_RUN = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(FIRST_RUN)


def said(author, text, message_id='m2'):
    return {'type': 'event', 'body': {'kind': 'chat_message', 'author': author, 'text': text, 'message_id': message_id}}


def status(state):
    return {'type': 'event', 'body': {'kind': 'agent_status', 'state': state, 'detail': ''}}


ACCEPTED = {'type': 'action_result', 'request_id': 'task', 'result': {'result': 'message_accepted', 'message_id': 'm1'}}
MINE = said('user', FIRST_RUN.TASK, 'm1')


class Ended(Exception):
    """The script asked for more than the broker sent."""


class FirstRun(unittest.TestCase):
    def run_with(self, *frames):
        """What first-run.py returns and prints, given `frames` in turn."""
        left = iter(frames)

        def receive(_sock):
            for frame in left:
                return frame
            raise Ended

        class Sock:
            def settimeout(self, _secs):
                pass

        FIRST_RUN.handshake = lambda _connect, _name: (Sock(), None)
        FIRST_RUN.send = lambda _sock, _frame: None
        FIRST_RUN.receive = receive
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            code = FIRST_RUN.main('unused')
        return code, out.getvalue()

    def test_a_notice_before_the_answer_is_printed_and_the_answer_waited_for(self):
        code, out = self.run_with(ACCEPTED, MINE, status('working'), said('system', 'Now kept.'), said('agent', 'Hello.'))
        self.assertEqual(code, 0)
        self.assertIn('hatchling: Now kept.', out)
        self.assertTrue(out.endswith('agent: Hello.\n'))

    def test_a_run_that_failed_ends_it_once_the_agent_is_idle(self):
        code, out = self.run_with(ACCEPTED, MINE, status('working'), said('system', 'No model.'), status('idle'))
        self.assertEqual(code, 1)
        self.assertIn('hatchling: No model.', out)

    def test_a_notice_and_a_failure_are_both_printed(self):
        code, out = self.run_with(ACCEPTED, MINE, said('system', 'Now kept.'), said('system', 'No model.'), status('idle'))
        self.assertEqual(code, 1)
        self.assertLess(out.index('Now kept.'), out.index('No model.'))

    def test_what_came_before_the_task_is_not_about_it(self):
        code, out = self.run_with(status('idle'), said('system', 'Earlier.', 'm0'), said('agent', 'Old.', 'm0b'), ACCEPTED,
                                  status('idle'), MINE, said('agent', 'Hello.'))
        self.assertEqual(code, 0)
        self.assertNotIn('Earlier.', out)
        self.assertNotIn('Old.', out)

    def test_idle_with_nothing_said_is_not_the_end(self):
        code, _ = self.run_with(ACCEPTED, MINE, status('idle'), said('agent', 'Hello.'))
        self.assertEqual(code, 0)


if __name__ == '__main__':
    unittest.main()
