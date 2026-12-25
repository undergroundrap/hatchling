import contextlib
import importlib.util
import io
from pathlib import Path
import sys
import subprocess
import unittest

examples = Path(__file__).resolve().parents[1] / 'docs/examples'
sys.path.insert(0, str(examples))
path = examples / 'first-run.py'
spec = importlib.util.spec_from_file_location('first_run', path)
example = importlib.util.module_from_spec(spec)
spec.loader.exec_module(example)

class UsageTests(unittest.TestCase):
    def test_the_task_is_one_line(self):
        self.assertTrue(example.TASK and '\n' not in example.TASK)

    def test_it_waits_for_a_broker_that_is_starting(self):
        # The README starts the broker and runs this at once: its socket
        # may come a moment later.
        import socket
        import tempfile
        import threading
        import time
        with tempfile.TemporaryDirectory() as tmp:
            path = str(Path(tmp) / 'api.sock')
            server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)

            def start():
                time.sleep(0.5)
                server.bind(path)
                server.listen(1)

            starting = threading.Thread(target=start)
            starting.start()
            client = example.connect(path, wait=10)
            starting.join()
            accepted, _ = server.accept()
            for end in (client, accepted, server):
                end.close()
            with self.assertRaises(FileNotFoundError):
                example.connect(str(Path(tmp) / 'never.sock'), wait=0.5)

    def test_wrong_arguments_exit_usage_before_connecting(self):
        for args in ([], ['/no-such-broker.sock', '18089']):
            with self.subTest(args=args):
                result = subprocess.run([sys.executable, str(path), *args],
                                        capture_output=True, text=True, timeout=5)
                self.assertEqual(result.returncode, 64)
                self.assertIn('Usage: python3 docs/examples/first-run.py', result.stderr)
                self.assertNotIn('Traceback', result.stderr)

def said(author, text, message_id='m2'):
    return {'type': 'event', 'body': {'kind': 'chat_message', 'author': author, 'text': text, 'message_id': message_id}}


def status(state):
    return {'type': 'event', 'body': {'kind': 'agent_status', 'state': state, 'detail': ''}}


ACCEPTED = {'type': 'action_result', 'request_id': 'task', 'result': {'result': 'message_accepted', 'message_id': 'm1'}}
MINE = said('user', example.TASK, 'm1')


class Ended(Exception):
    """The script asked for more than the broker sent."""


class AnswerTests(unittest.TestCase):
    # A notice of Hatchling's own doesn't end the wait (#1459); a run that failed does.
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

        example.handshake = lambda _connect, _name: (Sock(), None)
        example.send = lambda _sock, _frame: None
        example.receive = receive
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            code = example.main('unused')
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
