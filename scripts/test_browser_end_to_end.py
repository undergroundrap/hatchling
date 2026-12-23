import json
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import browsing_model as model
import sign_in_site as site


def tool(result):
    return {'role': 'tool', 'content': result}


def shown(text, elements):
    return json.dumps({'url': model.BROWSER_URL, 'title': site.TITLE, 'text': text, 'truncated': False,
                       'elements': [{'id': id_, 'role': role, 'name': name} for id_, role, name in elements]})


FORM = shown('Sign in', [(1, 'textbox', 'Email'), (2, 'password', 'Password'), (3, 'button', 'Sign in')])
FILLED = shown('Sign in', [(4, 'textbox', 'Email: [hidden]'), (5, 'password', 'Password'), (6, 'button', 'Sign in')])


def asked(*results):
    return [{'role': 'user', 'content': model.SIGN_IN_TASK}, *map(tool, results)]


def called(message):
    call = message['tool_calls'][0]['function']
    return call['name'], json.loads(call['arguments'])


class SignInModelTests(unittest.TestCase):
    def test_it_opens_the_site_signs_in_sends_the_form_and_says_what_the_site_said(self):
        self.assertEqual(called(model.next_message(asked())),
                         ('browser_open', {'url': model.BROWSER_URL, 'reason': model.SIGN_IN_REASON}))
        self.assertEqual(called(model.next_message(asked(FORM))),
                         ('browser_sign_in', {'password_element': 2, 'username_element': 1}))
        self.assertEqual(called(model.next_message(asked(FORM, FILLED))),
                         ('browser_act', {'element': 6, 'action': 'click'}))
        done = shown(site.SIGNED_IN, [])
        self.assertEqual(model.next_message(asked(FORM, FILLED, done))['content'], model.SIGNED_IN)

    def test_it_says_why_when_it_cant(self):
        refused = 'the owner keeps no sign-in for this site'
        said = model.next_message(asked(FORM, refused))['content']
        self.assertTrue(said.startswith(model.NOT_SIGNED_IN) and refused in said, said)
        no_form = shown('Nothing here', [(1, 'link', 'Home')])
        self.assertIn('no sign-in form', model.next_message(asked(no_form))['content'])
        still = shown('Sign in', [])
        self.assertIn("didn't say", model.next_message(asked(FORM, FILLED, still))['content'])

    def test_a_tasks_steps_are_its_own_and_the_first_task_is_unchanged(self):
        # The chat's earlier task, and its tool results, are history.
        earlier = [{'role': 'user', 'content': 'Use the browser, then tell me what happened.'},
                   tool('{"handed_back": true}'), {'role': 'assistant', 'content': 'done'}]
        self.assertEqual(called(model.next_message(earlier + asked()))[0], 'browser_open')
        first = [{'role': 'user', 'content': 'Use the browser, then tell me what happened.'}]
        self.assertEqual(called(model.next_message(first)),
                         ('browser_open', {'url': model.BROWSER_URL, 'reason': model.REASON}))


class MemoryModelTests(unittest.TestCase):
    def test_it_reads_until_the_browser_stops_opens_the_site_again_and_says_how_it_went(self):
        def after(*results):
            with mock.patch.object(model.time, 'sleep'):
                return model.next_message([{'role': 'user', 'content': model.MEMORY_TASK}, *map(tool, results)])

        opened = ('browser_open', {'url': model.BROWSER_URL, 'reason': model.MEMORY_REASON})
        stopped = f'{{"error": "{model.BROWSER_STOPPED}"}}'
        self.assertEqual(called(after()), opened)
        self.assertEqual(called(after(FORM)), ('browser_read', {}))
        self.assertEqual(called(after(FORM, FORM)), ('browser_read', {}))
        self.assertEqual(called(after(FORM, stopped)), opened)
        self.assertEqual(after(FORM, stopped, FORM)['content'], model.RESTARTED)
        again = after(FORM, stopped, stopped)['content']
        self.assertTrue(again.startswith(model.NOT_RESTARTED), again)

    def test_it_looks_for_what_the_agent_is_told(self):
        tools = os.path.join(os.path.dirname(os.path.abspath(__file__)), '../crates/hatchling-agent/src/tools.rs')
        with open(tools, encoding='utf-8') as source:
            told = source.read().split('const fn browser_failure_text(')[1].split('\n}\n')[0]
        # Of this failure and no other: with another's words it would read on until the test gives up.
        said = [arm.split('=>')[0].strip() for arm in told.split('BrowserFailure::') if model.BROWSER_STOPPED in arm]
        self.assertEqual(said, ['OutOfMemory'])


@unittest.skipUnless(sys.platform.startswith('linux'), 'the proof reads /proc')
class StarvingTests(unittest.TestCase):
    def test_the_browsers_cell_is_found_by_its_program_in_any_group_of_it(self):
        import browser_end_to_end as proof
        with tempfile.TemporaryDirectory() as root:
            proc, cells = Path(root, 'proc'), Path(root, 'cells')
            for pid, program in ((1, b'/usr/bin/hatchling-agent'), (2, b'/b/shell'), (3, b'/b/not-the-shell')):
                (proc / str(pid)).mkdir(parents=True)
                (proc / str(pid) / 'cmdline').write_bytes(program + b'\0--headless\0')
            for group, pids in (('cell-1', '1\n3\n'), ('cell-2', ''), ('cell-2/inner', '9\n2\n')):
                (cells / group).mkdir(parents=True)
                (cells / group / 'cgroup.procs').write_text(pids)
            (cells / 'memory.max').write_text('max')
            self.assertEqual(proof.browser_cells(cells, 'shell', proc), [cells / 'cell-2'])
            self.assertEqual(proof.browser_cells(cells, 'nothing', proc), [])

    def test_the_test_looks_for_the_brokers_own_words(self):
        import browser_end_to_end as proof
        ops = os.path.join(os.path.dirname(os.path.abspath(__file__)), '../crates/hatchling-broker/src/browser_ops.rs')
        with open(ops, encoding='utf-8') as source:
            self.assertIn(f'"{proof.OUT_OF_MEMORY}"', source.read())


class SiteTests(unittest.TestCase):
    def test_a_form_body_is_read_for_its_email_and_password_alone(self):
        self.assertEqual(site.sent(b'email=zoe%40a.example&password=p%26w+1&other=x'),
                         {'email': 'zoe@a.example', 'password': 'p&w 1'})
        self.assertEqual(site.sent(b'password='), {'email': None, 'password': ''})

    def test_the_model_looks_for_what_the_site_says(self):
        self.assertIn(model.SITE_SIGNED_IN, site.DONE)
        self.assertEqual(model.SITE_SIGNED_IN, site.SIGNED_IN)

    def test_a_sign_in_sets_a_session_the_page_can_show(self):
        cookie = site.session_cookie('session-canary')
        self.assertTrue(cookie.startswith('session=session-canary;'), cookie)
        self.assertIn('Secure', cookie)
        self.assertNotIn('HttpOnly', cookie, 'the page must be able to show it')
        self.assertIn(f'"{site.SESSION_SHOWN}" + document.cookie', site.DONE)


@unittest.skipUnless(sys.platform.startswith('linux'), 'reads /proc')
class WhereHeldTests(unittest.TestCase):
    def test_a_copy_is_placed_with_what_is_before_it_masked(self):
        import browser_end_to_end as proof
        username, password = proof.CANARIES
        token = b'0123456789abcdef0123456789abcdef'
        held = bytearray(b'"token":"' + token + b'","username":"' + username + b'","password":"' + password + b'"')
        found = proof.where_held(os.getpid(), password)
        self.assertTrue(found, 'the copy planted here')
        shown = [before for _, before in found if before.endswith('"password":"')]
        self.assertTrue(shown, found)
        self.assertIn('"username":"<canary>"', shown[0])
        self.assertNotIn(token.decode(), ''.join(before for _, before in found))
        del held


if __name__ == '__main__':
    unittest.main()
