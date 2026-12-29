"""Files given with a message (#612), in a real browser: the live app over a stand-in for its
connection to Hatchling, in the page. What's asked of it is kept in `window.__broker`."""
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import shutil
import threading
import unittest
from playwright.sync_api import sync_playwright, expect

DIST = Path(__file__).resolve().parents[2] / 'dist'
TOKEN = '0123456789abcdef' * 2
# The welcome is the one the unit tests use, so it's this version's.
WELCOME = "async () => (await import('/app/adapters/live/fixtures.js')).SAMPLE_WELCOME"
# Takes files, messages and a call. A file named secret.txt holds a secret, stuck.txt is never read, waits.txt is kept outside the inbox till the owner's yes, and nowhere.txt can't be.
BROKER = """(() => {
    const welcome = WELCOME_HERE, order = [], inbox = [], waits = [];
    let socket, seq = 0, uploads = 0, upload;
    const say = frame => socket?.dispatchEvent(new MessageEvent('message', { data: JSON.stringify(frame) }));
    const tell = body => say({ type: 'event', seq: ++seq, ts: '2026-12-23T09:00:00Z', body });
    const chat = (id, author, text) => tell({ kind: 'chat_message', chat_id: 'local', message_id: id, author, text });
    const held = (file, state) => tell({ kind: 'file_held', chat_id: 'local', message_id: file.upload_id, name: file.name, bytes: file.bytes, since: file.since, state });
    const settle = (file, give) => {
        waits.splice(waits.indexOf(file), 1);
        order.push(`${give ? 'puts' : 'drops'} ${file.name}`);
        if (give) {
            inbox.push(`0009-${file.name}`);
            tell({ kind: 'file_in', chat_id: 'local', message_id: file.upload_id, name: file.name, placed_as: `0009-${file.name}`, bytes: file.bytes, holds_secret: true });
        }
        else
            held(file, 'let_go');
        tell({ kind: 'activity', state: 'success', event: { event: 'file_in', event_id: `${file.upload_id}:settled`, run_id: 'api', ts: '2026-12-23T09:00:00Z', bytes: file.bytes, ended: give ? 'placed' : 'abandoned', answered: give ? 'yes' : 'no', upload_id: file.upload_id, ...(give ? { name: `0009-${file.name}` } : {}) } });
        return { result: 'file_answered', upload_id: file.upload_id, give };
    };
    const answer = action => {
        switch (action.action) {
            case 'list_inbox': return { result: 'inbox', files: inbox.map(name => ({ name, bytes: 3 })) };
            case 'list_waiting': return { result: 'waiting_files', files: waits };
            case 'begin_file_in':
                order.push(`begin ${action.name}`);
                upload = { id: `file-${++uploads}`, name: action.name, bytes: action.bytes };
                return { result: 'file_in_begun', upload_id: upload.id, part_bytes: 1024 };
            case 'file_in_part': return { result: 'file_in_part_taken', upload_id: action.upload_id, seq: action.seq };
            case 'end_file_in': {
                if (upload.name === 'nowhere.txt')
                    return { result: 'file_in_refused', reason: { refusal: 'refused', said: 'it has to wait for your yes, and Hatchling has nowhere to keep it until then' } };
                if (upload.name === 'waits.txt') {
                    const file = { upload_id: upload.id, name: upload.name, bytes: upload.bytes, since: 1790000000 };
                    waits.push(file);
                    held(file, 'waits');
                    return { result: 'file_in_waits', file };
                }
                const file = { chat_id: 'local', message_id: upload.id, name: upload.name, placed_as: `000${uploads}-${upload.name}`, bytes: upload.bytes, holds_secret: upload.name === 'secret.txt' };
                order.push(`placed ${upload.name}`);
                inbox.push(file.placed_as);
                tell({ kind: 'file_in', ...file });
                return { result: 'file_in_placed', upload_id: upload.id, file };
            }
            case 'answer_file':
                if (waits.some(file => file.upload_id === action.upload_id))
                    return settle(waits.find(file => file.upload_id === action.upload_id), action.give);
                order.push(`tell of ${action.upload_id}`);
                return { result: 'file_answered', upload_id: action.upload_id, give: true };
            case 'send_message': {
                const id = `msg-${order.push(`message ${action.text}`)}`;
                chat(id, 'user', action.text);
                tell({ kind: 'agent_status', state: 'working', detail: '' });
                chat(`${id}-answer`, 'agent', 'Done.');
                tell({ kind: 'agent_status', state: 'idle', detail: '' });
                return { result: 'message_accepted', message_id: id };
            }
            case 'start_call':
                setTimeout(() => say({ type: 'call', call_id: 'call-1', update: { told: 'state', now: { state: 'listening' } } }), 50);
                return { result: 'call_started', call_id: 'call-1' };
            case 'call_sound':
            case 'end_call': return { result: 'call_taken', call_id: action.call_id };
            default: return { result: 'refused', reason: 'unavailable' };
        }
    };
    window.__broker = { order };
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
                else if (frame.type === 'action')
                    say({ type: 'action_result', request_id: frame.request_id, result: answer(frame.action) });
            });
        }
        close() { }
    };
    const slice = Blob.prototype.slice;
    File.prototype.slice = function (...of) { return this.name === 'stuck.txt' ? { arrayBuffer: () => new Promise(() => { }) } : slice.apply(this, of); };
})()"""


class Files(SimpleHTTPRequestHandler):
    """The built app, by a server of its own on this computer: a page may use the microphone there, and what hears a call isn't asked for where Playwright could answer."""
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


class FileTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = ThreadingHTTPServer(('127.0.0.1', 0), partial(Files, directory=str(DIST)))
        cls.site = f'http://127.0.0.1:{cls.server.server_port}'
        threading.Thread(target=cls.server.serve_forever, daemon=True).start()
        cls.playwright = sync_playwright().start()
        executable = os.environ.get('CHROMIUM_PATH') or shutil.which('chromium') or shutil.which('chromium-browser')
        cls.browser = cls.playwright.chromium.launch(**({'executable_path': executable} if executable else {}), headless=True, args=['--no-sandbox', '--use-fake-device-for-media-stream', '--use-fake-ui-for-media-stream'])

    @classmethod
    def tearDownClass(cls):
        cls.browser.close()
        cls.playwright.stop()
        cls.server.shutdown()
        cls.server.server_close()

    def setUp(self):
        self.context = self.browser.new_context(viewport={'width': 1280, 'height': 844}, reduced_motion='reduce')
        self.page = self.context.new_page()
        self.page.set_default_timeout(6000)
        self.errors = []
        self.page.on('pageerror', lambda e: self.errors.append(str(e)))
        self.page.goto(f'{self.site}/empty')
        self.page.add_init_script(BROKER.replace('WELCOME_HERE', json.dumps(self.page.evaluate(WELCOME))))
        self.page.goto(f'{self.site}/index.html#hatchling-ui={TOKEN}')
        expect(self.page.locator('.give-file-button')).to_be_visible()

    def tearDown(self):
        self.context.close()
        self.assertEqual(self.errors, [])

    def give(self, name):
        with self.page.expect_file_chooser() as chosen:
            self.page.locator('.give-file-button').click()
        chosen.value.set_files({'name': name, 'mimeType': 'text/plain', 'buffer': b'abc'})
        expect(self.page.locator('.file-tray-card')).to_have_count(1)

    def send(self, words):
        self.page.locator('#message-input').fill(words)
        self.page.locator('#message-input').press('Enter')

    def order(self):
        return self.page.evaluate('() => window.__broker.order')

    def test_without_internet_the_app_still_talks_to_this_computer(self):
        self.context.set_offline(True)
        self.assertFalse(self.page.evaluate('() => navigator.onLine'))
        self.send('No internet here')
        expect(self.page.locator('.message-row.user').last).to_contain_text('No internet here')
        self.assertEqual(self.order(), ['message No internet here'])

    def test_a_file_never_read_locks_nobody_out(self):
        self.give('stuck.txt')
        self.send('Read it')
        note = self.page.locator('#file-tray-note')
        expect(note).to_contain_text('Giving Hatchling your file.')
        self.page.locator('#hold-message').click()
        expect(note).to_have_count(0)
        expect(self.page.locator('#message-input')).to_be_editable()
        expect(self.page.locator('#message-input')).to_have_value('Read it')
        # Sent again, and its card taken away as it's read: the message is still there, and goes without it.
        self.page.locator('#message-input').press('Enter')
        expect(note).to_contain_text('Giving Hatchling your file.')
        self.page.get_by_role('button', name='Take away stuck.txt').click()
        expect(self.page.locator('.file-tray-card')).to_have_count(0)
        expect(note).to_contain_text('You took the file away')
        self.assertEqual(self.order(), ['begin stuck.txt', 'begin stuck.txt'])
        self.page.locator('#message-input').press('Enter')
        expect(self.page.locator('.message-row.user').last).to_contain_text('Read it')
        self.assertEqual(self.order()[-1], 'message Read it')

    def test_a_message_held_back_in_a_call_leaves_the_calls_question(self):
        self.page.locator('#call-start').click()
        expect(self.page.locator('.call-words')).to_contain_text('Listening')
        self.give('secret.txt')
        self.send('Read it')
        note = self.page.locator('#file-tray-note')
        expect(note).to_contain_text('Your message hasn’t gone')
        self.page.locator('#hold-message').click()
        expect(note).to_contain_text('In your call it hears only silence')
        expect(self.page.locator('.call-words')).to_contain_text('It hears only silence for now')
        expect(self.page.locator('#message-input')).to_have_value('Read it')
        expect(self.page.locator('#hold-message')).to_have_count(0)
        self.page.locator('#send-anyway').click()
        expect(note).to_have_count(0)
        expect(self.page.locator('.call-words')).to_contain_text('Listening')
        self.assertEqual(self.order(), ['begin secret.txt', 'placed secret.txt', 'tell of file-1'])

    def answer(self, where, name):
        # An answer counts once it has stood where it is for half a second.
        press = where.get_by_role('button', name=name, exact=True)
        expect(press).to_be_visible()
        self.page.wait_for_timeout(700)
        press.click()

    def test_a_file_that_waits_goes_in_by_the_yes_above_the_message_box(self):
        self.give('waits.txt')
        self.send('Read it')
        note = self.page.locator('#file-tray-note')
        expect(note).to_contain_text('waits.txt waits for your yes, and so does your message. The agent can’t reach it until then.')
        expect(note).to_contain_text('at least seven days')
        card = self.page.locator('.given-card')
        expect(card).to_contain_text('Waiting for your yes.')
        # What the answers do is said once: above the message box, and on the card once the message is held back.
        self.assertNotIn('seven days', card.text_content())
        self.answer(note, 'Don’t send yet')
        expect(card).to_contain_text('at least seven days')
        self.page.locator('#message-input').press('Enter')
        self.assertEqual(self.order(), ['begin waits.txt'])
        self.answer(note, 'Give it to the agent: waits.txt')
        expect(note).to_have_count(0)
        expect(self.page.locator('.message-row.user').last).to_contain_text('Read it')
        expect(self.page.locator('.given-card')).to_contain_text('In the agent’s inbox as 0009-waits.txt')
        self.assertEqual(self.order(), ['begin waits.txt', 'puts waits.txt', 'message Read it'])

    def test_a_file_that_cant_be_kept_until_the_yes_isnt_given(self):
        self.give('nowhere.txt')
        self.send('Read it')
        expect(self.page.locator('.file-tray-card')).to_contain_text('It wasn’t taken: it has to wait for your yes, and Hatchling has nowhere to keep it until then. Nothing was put.')
        expect(self.page.locator('#message-input')).to_have_value('Read it')
        expect(self.page.locator('.given-card')).to_have_count(0)
        self.assertEqual(self.order(), ['begin nowhere.txt'])

    def test_activity_says_by_whose_word_a_file_was_given(self):
        for name, said in [('Give it to the agent: waits.txt', 'A file was given, by your yes'), ('Don’t give it: waits.txt', 'A file wasn’t given, by your no')]:
            self.give('waits.txt')
            self.send('Read it')
            self.answer(self.page.locator('.given-card').last, name)
            self.page.get_by_role('tab', name='Activity', exact=True).click()
            self.page.get_by_text('Files for the agent').first.click()
            expect(self.page.get_by_text(said).first).to_be_visible()
            self.page.keyboard.press('Escape')

    def test_a_press_as_the_answers_come_up_gives_nothing(self):
        self.page.evaluate("""() => new MutationObserver((_, seen) => {
            const give = document.querySelector('[id^="give-"][id$="-in-chat"]');
            if (give) { seen.disconnect(); window.__pressed = true; give.click(); }
        }).observe(document.body, { subtree: true, childList: true })""")
        self.give('waits.txt')
        self.send('Read it')
        self.page.wait_for_function('() => window.__pressed === true')
        note = self.page.locator('#file-tray-note')
        self.answer(note, 'Don’t send yet')
        self.assertEqual(self.order(), ['begin waits.txt'])

    def test_a_no_on_the_chats_card_keeps_the_message(self):
        self.give('waits.txt')
        self.send('Read it')
        card = self.page.locator('.given-card')
        self.answer(card, 'Don’t give it: waits.txt')
        expect(card).to_contain_text('Not given to the agent. Hatchling’s copy is deleted.')
        expect(card.locator('button')).to_have_count(0)
        expect(self.page.locator('#file-tray-note')).to_contain_text('The agent wasn’t given the file, so your message hasn’t been sent.')
        expect(self.page.locator('#message-input')).to_have_value('Read it')
        self.assertEqual(self.order(), ['begin waits.txt', 'drops waits.txt'])

    def test_notifications_leads_to_a_file_that_waits_and_its_answers_fit_a_phone(self):
        self.give('waits.txt')
        self.send('Read it')
        note = self.page.locator('#file-tray-note')
        self.answer(note, 'Send without it')
        expect(note).to_have_count(0)
        self.assertEqual(self.order()[-1], 'message Read it')
        self.page.goto(f'{self.page.url.split("#")[0]}#notifications')
        need = self.page.locator('#need-file-1')
        expect(need).to_contain_text('A file waits for your yes')
        self.page.set_viewport_size({'width': 375, 'height': 812})
        need.click()
        card = self.page.locator('#waiting-file-1-in-library')
        expect(card).to_be_focused()
        self.assertLessEqual(self.page.evaluate('() => document.documentElement.scrollWidth'), 375)
        # All at once: the page may be drawn anew between two questions, and a button of the old one has no place.
        places = self.page.evaluate("""() => [...document.querySelectorAll('#waiting-file-1-in-library .file-answers button')].map(button => {
            const { left, right, width } = button.getBoundingClientRect();
            return { left, right, width };
        })""")
        self.assertGreater(len(places), 0)
        for place in places:
            self.assertGreater(place['width'], 0)
            self.assertGreaterEqual(place['left'], 0)
            self.assertLessEqual(place['right'], 375)
        self.answer(card, 'Give it to the agent: waits.txt')
        expect(card).to_have_count(0)
        expect(self.page.locator('[data-inbox="0009-waits.txt"]')).to_be_visible()


if __name__ == '__main__':
    unittest.main(verbosity=2)
