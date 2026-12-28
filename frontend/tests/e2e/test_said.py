"""What the owner has said, on the Memory page (WO-081), in a real browser: the live app over a stand-in
for its connection to Hatchling, in the page. What's asked of it is kept in `window.__broker`."""
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import shutil
import threading
import unittest
from playwright.sync_api import sync_playwright, expect

ROOT = Path(__file__).resolve().parents[2]
DIST = ROOT / 'dist'
TOKEN = '0123456789abcdef' * 2
# axe-core is a development dependency for the tests alone. Nothing of it is ever in dist/.
AXE = ROOT / 'node_modules' / 'axe-core' / 'axe.min.js'
SEVERE = """async () => (await axe.run(document, { resultTypes: ['violations'], iframes: false, rules: { 'label-content-name-mismatch': { enabled: false } } })).violations
    .filter(rule => ['serious', 'critical'].includes(rule.impact)).flatMap(rule => rule.nodes.map(node => `${rule.id} ${node.target.join(' ')}`))"""
# The welcome is the one the unit tests use, so it's this version's.
WELCOME = "async () => (await import('/app/adapters/live/fixtures.js')).SAMPLE_WELCOME"
# Keeps 60 messages, a page of 25 at a time, and one memory. What `fails` names isn't done, and what `silent` names is never answered.
# A deletion of all that fails takes what's listed and leaves some behind, which stays so past a reload.
BROKER = """(() => {
    const welcome = WELCOME_HERE, DAY = 86400, order = [], fails = new Set(), silent = new Set();
    const TOLD = ['Anselm came by for the torque wrench and has it until the summer, so we had coffee, and the milk was off.', 'Dentist on Thursday at ten. Remind me the evening before.',
        'I moved the seedlings to the back porch; the front gets too much wind.', 'No lists in your answers, please. Whole sentences.', 'Booked the 7:40 train for the trip to my sister.'];
    let said = Array.from({ length: 60 }, (_, at) => ({ id: `said/${60 - at}`, at: 1798106400 - at * DAY, chat_id: 'local', text: TOLD[at] ?? `Note ${60 - at}: the garden needs water again.` }));
    said[5] = { ...said[5], text: '<img src=x onerror="window.__ran=1"> ' + 'Terms and conditions apply. '.repeat(40) + 'The deposit is 300.', pasted: true };
    let isSomeLeft = sessionStorage.getItem('some-left') === 'yes';
    if (isSomeLeft)
        said = [];
    const leaves = isSome => { isSomeLeft = isSome; sessionStorage.setItem('some-left', isSome ? 'yes' : 'no'); };
    let on = true, memories = [{ id: 'user/a', content: 'Anselm has the torque wrench.', kept_at: 1798106400, approved: true, from: { from: 'chat', chat: 'local' } }], socket, seq = 0;
    const say = frame => socket?.dispatchEvent(new MessageEvent('message', { data: JSON.stringify(frame) }));
    const tell = body => say({ type: 'event', seq: ++seq, ts: '2026-12-24T09:00:00Z', body });
    const list = ({ find, after }) => {
        const has = (find ?? '').toLowerCase().split(/\\s+/).filter(Boolean);
        const all = said.filter(({ text }) => has.every(word => text.toLowerCase().includes(word)));
        const rest = after == null ? all : all.filter(({ id }) => Number(id.slice(5)) < Number(after.slice(5)));
        const messages = rest.slice(0, 25);
        return { result: 'listed', on, messages, ...(rest.length > 25 ? { next: messages.at(-1).id } : {}), ...(after == null ? { count: all.length, ...(said.length ? { since: said.at(-1).at } : {}), ...(isSomeLeft ? { unread: true } : {}) } : {}) };
    };
    const doSaid = op => {
        if (fails.has(op.op) && op.op === 'forget_all') {
            said = [];
            leaves(true);
        }
        if (fails.has(op.op))
            return { result: 'failed' };
        switch (op.op) {
            case 'list': return list(op);
            case 'forget': {
                const was = said.length;
                said = said.filter(({ id }) => id !== op.id);
                return { result: said.length === was ? 'not_found' : 'forgotten' };
            }
            case 'forget_all': said = []; leaves(false); return { result: 'forgotten' };
            case 'keep': on = op.on; if (!on) said = []; return { result: 'kept', on };
        }
    };
    const doMemory = op => {
        switch (op.op) {
            case 'list': return { result: 'listed', kept: memories };
            case 'mode': return { result: 'mode', mode: 'automatic' };
            case 'recently_forgotten': return { result: 'recently_forgotten', forgotten: [] };
            case 'forget': {
                memories = [];
                said = said.filter(({ id }) => id !== 'said/60');
                return { result: 'forgotten', messages: 1, alike: 1, stayed: [said.find(({ id }) => id === 'said/57')] };
            }
            default: return { result: 'off' };
        }
    };
    const answer = action => {
        switch (action.action) {
            case 'manage_said': return { result: 'said', outcome: doSaid(action.op) };
            case 'manage_memory': return { result: 'memory', outcome: doMemory(action.op) };
            case 'manage_review': return { result: 'review', outcome: { result: 'listed', items: [] } };
            case 'new_conversation':
                tell({ kind: 'chat_message', chat_id: 'local', message_id: `new-${++seq}`, author: 'system', text: 'New conversation. What you wrote in the last one is deleted for good.' });
                return { result: 'conversation_started', chat_id: 'local' };
            default: return { result: 'refused', reason: 'unavailable' };
        }
    };
    // Another message is kept, and Hatchling says something in the chat: an open page reads again, and is drawn anew.
    const happens = () => {
        said = [{ ...said[0], id: `said/${Number(said[0].id.slice(5)) + 1}`, text: 'One that came meanwhile.' }, ...said];
        tell({ kind: 'chat_message', chat_id: 'local', message_id: `told-${++seq}`, author: 'system', text: 'Something happened.' });
    };
    window.__broker = { order, fails, silent, happens };
    window.WebSocket = class extends EventTarget {
        constructor() {
            super();
            socket = this;
            setTimeout(() => this.dispatchEvent(new Event('open')));
        }
        send(text) {
            const frame = JSON.parse(text);
            setTimeout(() => {
                if (frame.type === 'hello')
                    say(welcome);
                else if (frame.type === 'action') {
                    if (['manage_said', 'new_conversation'].includes(frame.action.action))
                        order.push(frame.action);
                    if (!silent.has(frame.action.op?.op))
                        say({ type: 'action_result', request_id: frame.request_id, result: answer(frame.action) });
                }
            }, 20);
        }
        close() { }
    };
})()"""


class Files(SimpleHTTPRequestHandler):
    extensions_map = {**SimpleHTTPRequestHandler.extensions_map, '.js': 'text/javascript'}

    def do_GET(self):
        if self.path != '/empty':
            super().do_GET()
            return
        self.send_response(200)
        self.send_header('Content-Type', 'text/html')
        self.end_headers()
        self.wfile.write(b'<!doctype html><title>Empty</title>')

    def log_message(self, *_):
        pass


class SaidTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = ThreadingHTTPServer(('127.0.0.1', 0), partial(Files, directory=str(DIST)))
        cls.site = f'http://127.0.0.1:{cls.server.server_port}'
        threading.Thread(target=cls.server.serve_forever, daemon=True).start()
        cls.playwright = sync_playwright().start()
        executable = os.environ.get('CHROMIUM_PATH') or shutil.which('chromium') or shutil.which('chromium-browser')
        cls.browser = cls.playwright.chromium.launch(**({'executable_path': executable} if executable else {}), headless=True, args=['--no-sandbox'])

    @classmethod
    def tearDownClass(cls):
        cls.browser.close()
        cls.playwright.stop()
        cls.server.shutdown()
        cls.server.server_close()

    def setUp(self):
        self.context = None
        self.errors = []

    def tearDown(self):
        if self.context:
            self.context.close()
        self.assertEqual(self.errors, [])

    def open(self, width=1280, height=844, theme='dark', to='memory', clock=False, **more):
        if self.context:
            self.context.close()
        self.context = self.browser.new_context(viewport={'width': width, 'height': height}, reduced_motion='reduce', **more)
        self.page = self.context.new_page()
        self.page.set_default_timeout(6000)
        self.page.on('pageerror', lambda e: self.errors.append(str(e)))
        if clock:
            self.page.clock.install()
        self.page.goto(f'{self.site}/empty')
        self.page.evaluate("theme => localStorage.setItem('hatchling-preferences', JSON.stringify({ theme }))", theme)
        self.page.add_init_script(BROKER.replace('WELCOME_HERE', json.dumps(self.page.evaluate(WELCOME))))
        self.page.goto(f'{self.site}/index.html#hatchling-ui={TOKEN}')
        expect(self.page.locator('.give-file-button')).to_be_visible()
        if to == 'memory':
            self.page.evaluate("location.hash = '#memory'")
            expect(self.rows()).to_have_count(25)


    def rows(self):
        return self.page.locator('.memory-said > .said-list > .said-message')

    def asked(self, op=None):
        """What was asked of Hatchling since the last look: with `op`, only that."""
        order = self.page.evaluate('() => window.__broker.order.splice(0)')
        return [each for each in order if op is None or each.get('op', {}).get('op') == op]

    def focused(self):
        return self.page.evaluate('document.activeElement.id')

    def dialog(self):
        return self.page.locator('dialog[open]')

    def confirm(self, label):
        self.dialog().get_by_role('button', name=label, exact=True).click()

    def test_189_the_list_is_read_searched_and_gone_down(self):
        self.open()
        self.page.locator('#memory-to-said').click()
        self.assertEqual(self.focused(), 'memory-said')
        expect(self.page.locator('#memory-said')).to_be_in_viewport()
        expect(self.rows().first).to_contain_text('Anselm came by for the torque wrench')
        expect(self.rows().first).to_contain_text('2026')
        self.page.locator('#said-show-more').press('Enter')
        expect(self.rows()).to_have_count(50)
        self.page.locator('#said-show-more').press('Enter')
        expect(self.rows()).to_have_count(60)
        expect(self.page.locator('#said-show-more')).to_have_count(0)
        self.assertNotEqual(self.focused(), '', 'the keyboard goes on from the button that went')
        field = self.page.locator('#memory-said-find')
        self.asked()
        field.press_sequentially('Wrench summer', delay=20)
        expect(self.rows()).to_have_count(1)
        expect(self.page.locator('.said-found')).to_have_text('1 message has these words.')
        expect(self.page.locator('.memory-said > .sr-only[role=status]')).to_have_text('1 message has these words.')
        self.assertEqual([each['op'] for each in self.asked()], [{'op': 'list', 'find': 'Wrench summer'}], 'asked once the owner paused')
        # The page was drawn anew under the owner's fingers: they type on where they were.
        self.assertEqual(self.focused(), 'memory-said-find')
        self.page.keyboard.press('Home')
        self.page.keyboard.type('the ')
        expect(field).to_have_value('the Wrench summer')
        field.fill('no such words')
        expect(self.page.locator('.said-found')).to_have_text('None of your messages has these words.')
        field.fill('')
        expect(self.rows()).to_have_count(25)

    def test_190_one_message_is_deleted_with_the_keyboard_after_a_question(self):
        self.open()
        self.asked()
        self.page.locator('[id="said-forget-said/60"]').focus()
        self.page.keyboard.press('Enter')
        expect(self.dialog()).to_contain_text('Delete this message?')
        expect(self.dialog()).to_contain_text('Anselm came by')
        expect(self.dialog()).to_contain_text('an older backup')
        self.page.keyboard.press('Escape')
        expect(self.dialog()).to_have_count(0)
        self.assertEqual(self.asked(), [], 'Escape deletes nothing')
        self.assertEqual(self.focused(), 'said-forget-said/60')
        self.page.keyboard.press('Enter')
        self.confirm('Delete')
        expect(self.rows().first).to_contain_text('Dentist on Thursday')
        self.assertEqual(self.asked('forget'), [{'action': 'manage_said', 'op': {'op': 'forget', 'id': 'said/60'}}])
        self.assertEqual(self.focused(), 'said-forget-said/59', 'the keyboard goes on to the next one')
        expect(self.page.locator('.said-about')).to_contain_text('59 messages')
        # Not deleted, it's said, and it stays.
        self.page.evaluate("window.__broker.fails.add('forget')")
        self.page.locator('[id="said-forget-said/59"]').click()
        self.confirm('Delete')
        expect(self.page.locator('.toast.error')).to_contain_text('it may still be kept')
        expect(self.rows().first).to_contain_text('Dentist on Thursday')

    def test_191_everything_is_deleted_or_switched_off_only_after_a_question(self):
        self.open()
        self.asked()
        switch = self.page.get_by_role('switch', name='Keep what you write')
        switch.focus()
        self.page.keyboard.press('Space')
        expect(self.dialog()).to_contain_text('Everything you’ve said is deleted for good')
        self.confirm('Cancel')
        expect(self.dialog()).to_have_count(0)
        expect(switch).to_be_checked()
        self.assertEqual(self.asked(), [])
        self.page.locator('#said-forget-all').click()
        expect(self.dialog()).to_contain_text('not only those you see now')
        self.confirm('Cancel')
        self.assertEqual(self.asked(), [])
        self.page.locator('#said-forget-all').click()
        self.confirm('Delete everything')
        expect(self.page.locator('.memory-said')).to_contain_text('Nothing yet.')
        self.assertEqual([each['op'] for each in self.asked()], [{'op': 'forget_all'}])
        self.assertEqual(self.focused(), 'memory-said')
        self.open()
        self.asked()
        self.page.get_by_role('switch', name='Keep what you write').focus()
        self.page.keyboard.press('Space')
        self.confirm('Turn off and delete')
        expect(self.page.locator('.memory-said')).to_contain_text('Nothing is kept.')
        self.assertEqual([each['op'] for each in self.asked()], [{'op': 'keep', 'on': False}])
        expect(self.page.get_by_role('switch', name='Keep what you write')).not_to_be_checked()
        # Off, a new conversation has nothing to delete: it isn't offered.
        self.page.evaluate("location.hash = '#chat'")
        expect(self.page.locator('#chat-new-conversation')).to_be_visible()
        expect(self.page.locator('#chat-new-ways')).to_have_count(0)

    def test_202_a_deletion_of_all_that_failed_can_be_asked_again_after_a_reload_too(self):
        self.open()
        section, again = self.page.locator('.memory-said'), self.page.locator('#said-forget-all')
        self.page.evaluate("window.__broker.fails.add('forget_all')")
        again.click()
        self.confirm('Delete everything')
        for reloads in (False, True):
            if reloads:
                self.page.reload()
                self.page.evaluate("location.hash = '#memory'")
            expect(self.rows()).to_have_count(0)
            expect(section).to_contain_text('Some may still be here that can’t be listed.')
            expect(section).not_to_contain_text('Nothing yet.')
            expect(again).to_be_visible()
        again.click()
        self.confirm('Delete everything')
        expect(section).to_contain_text('Nothing yet.')
        expect(again).to_have_count(0)

    def test_192_a_download_is_every_message_in_one_file(self):
        self.open(accept_downloads=True)
        self.page.locator('#memory-said-find').fill('wrench')
        expect(self.rows()).to_have_count(1)
        with self.page.expect_download() as given:
            self.page.locator('#said-download').click()
        self.assertRegex(given.value.suggested_filename, r'^hatchling-what-you-said-\d{4}-\d\d-\d\d\.txt$')
        words = Path(given.value.path()).read_text(encoding='utf-8')
        self.assertEqual(words.count('\n---- '), 60)
        self.assertIn('Note 1: the garden needs water again.', words)
        self.assertIn('The deposit is 300.', words, 'a long one is whole')
        expect(self.page.locator('.toast')).to_contain_text('60 messages')
        # Half of them would pass for all: nothing is saved.
        files = []
        self.page.on('download', lambda file: files.append(file))
        self.page.evaluate("window.__broker.fails.add('list')")
        self.page.locator('#said-download').click()
        expect(self.page.locator('.toast.error')).to_contain_text('Nothing was saved.')
        self.assertEqual(files, [])

    def test_193_a_new_conversation_can_delete_what_was_written_in_the_last(self):
        self.open(to='chat')
        self.page.locator('#chat-new-conversation').click()
        expect(self.page.locator('body')).to_contain_text('New conversation.')
        self.assertEqual(self.asked(), [{'action': 'new_conversation', 'chat_id': 'local'}])
        self.page.locator('#chat-new-ways').focus()
        self.page.keyboard.press('Enter')
        self.page.keyboard.press('ArrowDown')
        self.page.keyboard.press('ArrowDown')
        self.page.keyboard.press('Enter')
        expect(self.dialog()).to_contain_text('waiting to be read for your memory tonight')
        self.page.keyboard.press('Escape')
        expect(self.dialog()).to_have_count(0)
        self.assertEqual(self.asked(), [])
        self.assertEqual(self.focused(), 'chat-new-ways')
        self.page.keyboard.press('Enter')
        self.page.get_by_role('button', name='New, and delete what I wrote here').click()
        self.confirm('Delete and start new')
        expect(self.dialog()).to_have_count(0)
        self.page.wait_for_function('() => window.__broker.order.length > 0')
        self.assertEqual(self.asked(), [{'action': 'new_conversation', 'chat_id': 'local', 'forget': True}])

    def test_203_a_menu_stays_open_and_its_choice_held_as_something_arrives(self):
        self.open(to='chat')
        self.page.locator('#chat-new-ways').focus()
        self.page.keyboard.press('Enter')
        self.page.keyboard.press('ArrowDown')
        self.page.keyboard.press('ArrowDown')
        self.page.evaluate("""() => { window.__was = document.querySelector('#chat-new-ways'); window.__broker.happens(); }""")
        self.page.wait_for_function("() => !window.__was.isConnected")
        self.page.keyboard.press('Enter')
        expect(self.dialog()).to_contain_text('waiting to be read for your memory tonight')

    def test_194_a_memory_forgotten_says_what_went_with_it_and_shows_what_stayed(self):
        self.open()
        self.page.locator('[id="memory-forget-user/a"]').click()
        expect(self.dialog()).to_contain_text('your messages that say all of it are deleted for good')
        self.confirm('Forget')
        expect(self.page.locator('.toast')).to_contain_text('One message of yours went too, for good. One other mentions it or a part of it and is still kept')
        stayed = self.page.locator('.said-alike')
        expect(stayed).to_contain_text('1 message that mentions what you just forgot, or a part of it,')
        expect(stayed.locator('.said-message')).to_have_count(1)
        expect(self.rows().first).to_contain_text('Dentist on Thursday')
        stayed.get_by_role('button', name='Delete').click()
        self.confirm('Delete')
        expect(stayed).to_have_count(0)
        self.assertEqual([each['op']['id'] for each in self.asked('forget')], ['said/57'])

    def test_195_what_was_never_read_or_answered_is_never_said_to_be_none_or_done(self):
        self.open(to='chat')
        self.page.evaluate("window.__broker.silent.add('list')")
        self.page.evaluate("location.hash = '#memory'")
        expect(self.page.locator('.memory-said')).to_contain_text('Loading your messages')
        expect(self.page.locator('.memory-said')).not_to_contain_text('Nothing yet')
        self.open()
        self.page.evaluate("window.__broker.fails.add('list')")
        self.page.locator('#memory-said-find').fill('wrench')
        expect(self.page.locator('.memory-said')).to_contain_text('What you’ve said couldn’t be read')
        self.page.evaluate("window.__broker.fails.delete('list')")
        self.page.locator('#said-retry').click()
        expect(self.rows()).to_have_count(1)
        self.page.evaluate("window.__broker.silent.add('forget')")
        self.page.locator('[id="said-forget-said/60"]').click()
        self.confirm('Delete')
        expect(self.page.locator('[id="said-forget-said/60"]')).to_have_attribute('aria-disabled', 'true')
        expect(self.rows()).to_have_count(1)
        expect(self.page.locator('.toast', has_text='Deleted for good')).to_have_count(0)

    def test_196_it_fits_a_phone_in_both_themes_and_what_was_sent_is_only_words(self):
        for theme in ('light', 'dark'):
            for width, height in ((375, 812), (1280, 844)):
                self.open(width, height, theme)
                self.assertEqual(self.page.evaluate('document.documentElement.dataset.theme'), theme)
                pasted = self.rows().nth(5)
                expect(pasted).to_contain_text('Pasted, so perhaps someone else’s words')
                expect(pasted).to_contain_text('<img src=x')
                expect(pasted).not_to_contain_text('The deposit is 300.')
                pasted.get_by_role('button', name='Show all of it').click()
                expect(pasted).to_contain_text('The deposit is 300.')
                self.assertIsNone(self.page.evaluate('window.__ran ?? null'), 'nothing sent is made HTML')
                self.assertEqual(self.page.locator('.memory-said img').count(), 0)
                wide = self.page.evaluate("() => [...document.querySelectorAll('.memory-said, .memory-said *')].filter(node => node.getBoundingClientRect().right > innerWidth + 1).map(node => node.className)")
                self.assertEqual(wide, [], f'{theme} {width}')
                self.page.evaluate('source => { (0, eval)(source); }', AXE.read_text(encoding='utf-8'))
                self.assertEqual(self.page.evaluate(SEVERE), [], f'{theme} {width}')
                self.page.locator('[id="said-forget-said/60"]').click()
                expect(self.dialog()).to_be_visible()
                self.assertEqual(self.page.evaluate(SEVERE), [], f'{theme} {width} asked')

    def test_197_a_press_while_something_happens_is_not_lost(self):
        """A browser clicks only what was pressed and let go: one drawn anew in between never was (the page's `press.ts`)."""
        def opened():
            """The page, drawn, by a clock that's stopped."""
            self.open(clock=True)
            # The memories above it are there: they'd move it from under the pointer.
            expect(self.page.locator('[id="memory-forget-user/a"]')).to_have_count(1)
            expect(self.page.locator('#said-forget-all')).to_have_count(1)
            self.page.clock.pause_at(self.page.evaluate('() => new Date(Date.now() + 60000).toISOString()'))
            self.page.clock.run_for(1000)

        lost = []
        for control in ('switch', 'button'):
            for by in ('key', 'mouse'):
                opened()
                pressed = self.page.get_by_role('switch', name='Keep what you write') if control == 'switch' else self.page.locator('#said-forget-all')
                pressed.focus()
                if by == 'mouse':
                    pressed.hover()
                self.page.keyboard.down('Space') if by == 'key' else self.page.mouse.down()
                self.page.evaluate('() => window.__broker.happens()')
                self.page.clock.run_for(300)
                self.page.keyboard.up('Space') if by == 'key' else self.page.mouse.up()
                self.page.clock.run_for(300)
                try:
                    expect(self.dialog()).to_have_count(1, timeout=1500)
                except AssertionError:
                    lost.append(f'{by} on a {control}')
                    continue
                # What happened meanwhile was only put off.
                expect(self.page.locator('.said-about')).to_contain_text('61 messages')
        self.assertEqual(lost, [])
        # Held for long, it isn't put off for ever.
        opened()
        self.page.locator('#said-forget-all').focus()
        self.page.keyboard.down('Space')
        self.page.evaluate('() => window.__broker.happens()')
        self.page.clock.run_for(900)
        expect(self.page.locator('.said-about')).to_contain_text('60 messages')
        self.page.clock.run_for(300)
        expect(self.page.locator('.said-about')).to_contain_text('61 messages')
        self.page.keyboard.up('Space')


if __name__ == '__main__':
    unittest.main(verbosity=2)
