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
# Takes files, messages and a call. A file named secret.txt holds a secret, and stuck.txt is never read.
BROKER = """(() => {
    const welcome = WELCOME_HERE, order = [], inbox = [];
    let socket, seq = 0, uploads = 0, upload;
    const say = frame => socket?.dispatchEvent(new MessageEvent('message', { data: JSON.stringify(frame) }));
    const tell = body => say({ type: 'event', seq: ++seq, ts: '2026-12-23T09:00:00Z', body });
    const chat = (id, author, text) => tell({ kind: 'chat_message', chat_id: 'local', message_id: id, author, text });
    const answer = action => {
        switch (action.action) {
            case 'list_inbox': return { result: 'inbox', files: inbox.map(name => ({ name, bytes: 3 })) };
            case 'begin_file_in':
                order.push(`begin ${action.name}`);
                upload = { id: `file-${++uploads}`, name: action.name, bytes: action.bytes };
                return { result: 'file_in_begun', upload_id: upload.id, part_bytes: 1024 };
            case 'file_in_part': return { result: 'file_in_part_taken', upload_id: action.upload_id, seq: action.seq };
            case 'end_file_in': {
                const file = { chat_id: 'local', message_id: upload.id, name: upload.name, placed_as: `000${uploads}-${upload.name}`, bytes: upload.bytes, holds_secret: upload.name === 'secret.txt' };
                order.push(`placed ${upload.name}`);
                inbox.push(file.placed_as);
                tell({ kind: 'file_in', ...file });
                return { result: 'file_in_placed', upload_id: upload.id, file };
            }
            case 'tell_of_file':
                order.push(`tell of ${action.upload_id}`);
                return { result: 'told_of_file', upload_id: action.upload_id };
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


if __name__ == '__main__':
    unittest.main()
