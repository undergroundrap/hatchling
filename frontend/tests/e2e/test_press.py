"""What's held down isn't drawn anew under it (#1462), in a real browser: a browser clicks only what's still
there as it's let go. The live app over a stand-in for its connection to Hatchling, in the page."""
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import shutil
import threading
import unittest
from playwright.sync_api import sync_playwright, expect, TimeoutError as PlaywrightTimeout

DIST = Path(__file__).resolve().parents[2] / 'dist'
TOKEN = '0123456789abcdef' * 2
# The welcome is the one the unit tests use, so it's this version's.
WELCOME = "async () => (await import('/app/adapters/live/fixtures.js')).SAMPLE_WELCOME"
# Has one memory, and keeps what it's asked to set in `window.__broker.set`. `happens` is Hatchling saying something in the chat.
BROKER = """(() => {
    const welcome = WELCOME_HERE, set = [];
    let socket, seq = 0;
    const say = frame => socket?.dispatchEvent(new MessageEvent('message', { data: JSON.stringify(frame) }));
    const memory = op => {
        switch (op.op) {
            case 'list': return { result: 'listed', kept: [{ id: 'user/a', content: 'Anselm has the torque wrench.', kept_at: 1798106400, approved: true, from: { from: 'chat', chat: 'local' } }] };
            case 'mode': return { result: 'mode', mode: 'automatic' };
            case 'set_mode': set.push(op.mode); return { result: 'mode', mode: op.mode };
            default: return { result: 'off' };
        }
    };
    window.__broker = { set, happens: () => say({ type: 'event', seq: ++seq, ts: '2026-12-24T09:00:00Z', body: { kind: 'chat_message', chat_id: 'local', message_id: `told-${seq}`, author: 'system', text: 'Something happened.' } }) };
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
                    say({ type: 'action_result', request_id: frame.request_id, result: frame.action.action === 'manage_memory' ? { result: 'memory', outcome: memory(frame.action.op) } : { result: 'refused', reason: 'unavailable' } });
            });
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


class PressTests(unittest.TestCase):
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
        self.context = self.browser.new_context(viewport={'width': 1280, 'height': 844}, reduced_motion='reduce')
        self.page = self.context.new_page()
        self.page.set_default_timeout(6000)
        self.errors = []
        self.page.on('pageerror', lambda e: self.errors.append(str(e)))
        self.page.goto(f'{self.site}/empty')
        self.page.add_init_script(BROKER.replace('WELCOME_HERE', json.dumps(self.page.evaluate(WELCOME))))

    def tearDown(self):
        self.context.close()
        self.assertEqual(self.errors, [])

    def open(self):
        self.page.goto('about:blank')
        self.page.goto(f'{self.site}/index.html#hatchling-ui={TOKEN}')
        expect(self.page.locator('.give-file-button')).to_be_visible()
        self.page.evaluate("location.hash = '#memory'")
        expect(self.page.locator('[id="memory-forget-user/a"]')).to_be_visible()

    def is_clicked(self, control, by, repeats=0):
        """Whether `control`, held down `by` a key or the mouse as something happens, is clicked once it's let go."""
        self.open()
        page = self.page
        pressed = page.get_by_role('switch', name='Keep what you tell it automatically') if control == 'switch' else page.get_by_role('button', name='Add a note')
        pressed.focus()
        if by == 'mouse':
            pressed.hover()
        page.evaluate("() => { document.querySelector('.memory-page').dataset.was = 'here'; }")
        page.keyboard.down('Space') if by == 'key' else page.mouse.down()
        page.evaluate('() => window.__broker.happens()')
        page.wait_for_timeout(300)
        for _ in range(repeats):
            page.keyboard.down('Space')
            page.wait_for_timeout(200)
        page.keyboard.up('Space') if by == 'key' else page.mouse.up()
        try:
            if control == 'switch':
                page.wait_for_function("() => window.__broker.set.join() === 'ask'", timeout=1500)
            else:
                expect(page.locator('dialog[open]')).to_have_count(1, timeout=1500)
        except (AssertionError, PlaywrightTimeout):
            return False
        # What happened meanwhile was only put off: the page is another now.
        expect(page.locator('.memory-page[data-was]')).to_have_count(0)
        return True

    def test_198_a_press_isnt_lost_when_the_page_is_drawn_anew_meanwhile(self):
        lost = [f'{by} on a {control}' for control in ('switch', 'button') for by in ('key', 'mouse') if not self.is_clicked(control, by)]
        self.assertEqual(lost, [])

    def test_199_nor_is_one_held_for_longer_than_the_page_waits(self):
        # A held key repeats, and so presses the control that was drawn meanwhile.
        lost = [control for control in ('switch', 'button') if not self.is_clicked(control, 'key', repeats=10)]
        self.assertEqual(lost, [])

    def test_200_a_release_that_never_comes_doesnt_stop_the_page(self):
        self.open()
        self.page.get_by_role('button', name='Add a note').focus()
        self.page.evaluate("() => { document.querySelector('.memory-page').dataset.was = 'here'; }")
        self.page.keyboard.down('Space')
        self.page.evaluate('() => window.__broker.happens()')
        self.page.wait_for_timeout(300)
        expect(self.page.locator('.memory-page[data-was]')).to_have_count(1)
        expect(self.page.locator('.memory-page[data-was]')).to_have_count(0)


if __name__ == '__main__':
    unittest.main()
