"""What's held down isn't drawn anew under it (#1462), in a real browser: a browser clicks only what's still
there as it's let go. The live app over a stand-in for its connection to Hatchling, in the page, by a clock
that only the test moves: a slow computer changes nothing. The stand-in answers without one."""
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
            queueMicrotask(() => this.dispatchEvent(new Event('open')));
        }
        send(text) {
            const frame = JSON.parse(text);
            queueMicrotask(() => {
                if (frame.type === 'hello')
                    say(welcome);
                else if (frame.type === 'action')
                    say({ type: 'action_result', request_id: frame.request_id, result: frame.action.action === 'manage_memory' ? { result: 'memory', outcome: memory(frame.action.op) } : frame.action.action === 'read_setup' && window.__broker.isPaused ? { result: 'setup', setup: { vault: { tier: 'file', keys: 0, codes: 0 }, paused: { by: 'owner' } } } : { result: 'refused', reason: 'unavailable' } });
            });
        }
        close() { }
    };
})()"""


# Beside that, one schedule, with how far a run of it got until that's cleared.
NOTES = """;(() => {
    const cleared = window.__cleared = [];
    const own = window.WebSocket.prototype.send;
    window.WebSocket.prototype.send = function (text) {
        const { type, request_id, action } = JSON.parse(text);
        const schedule = { list: { result: 'listed', schedules: [{ id: 'sch-1', kind: 'task', when: { every: 'cron', expr: '0 8 * * *', tz: 'UTC' }, channel: 'local', task: 'Read the pages', grants: [], next_due: 1798106400 }] }, 'list-parked': { result: 'parked', parked: [] }, 'list-held-hooks': { result: 'held-hooks', hooks: [] } };
        const text_ = 'Done: page 1. <img src=x onerror="window.__ran = 1"> [Left](https://a.example)';
        const result = action?.action === 'manage_schedule' ? { result: 'schedule', outcome: schedule[action.op.op] }
            : action?.action === 'list_schedule_notes' ? { result: 'schedule_notes', notes: cleared.length ? [] : [{ schedule_id: 'sch-1', text: text_, at: 1798020000, cut: false }], next: null, unread: false }
            : action?.action === 'clear_schedule_note' ? (cleared.push(action.schedule_id), { result: 'schedule_note_cleared', schedule_id: action.schedule_id })
            : null;
        if (type !== 'action' || result === null)
            return own.call(this, text);
        queueMicrotask(() => this.dispatchEvent(new MessageEvent('message', { data: JSON.stringify({ type: 'action_result', request_id, result }) })));
    };
})()"""


# A finger's click is an event of its own, after the release, and Chromium gives it to what's in its place by then. What
# a browser may do between the two, it does here each time: what's due at once is run as the finger's let go, and the
# rest waits. The finger is what brings the owner back to this window, so what's set up is read again: Hatchling was
# paused meanwhile, elsewhere, and the note that says so moves the whole page down.
BETWEEN = """() => {
    const due = new Map();
    let last = 1e9;
    window.setTimeout = (run, ms = 0) => { due.set(++last, { run, ms }); return last; };
    window.requestAnimationFrame = run => window.setTimeout(() => run(performance.now()));
    window.clearTimeout = window.cancelAnimationFrame = id => { due.delete(id); };
    window.__runDue = () => {
        for (let turn = 0; turn < 20; turn++)
            for (const [id, { run, ms }] of [...due])
                if (ms === 0 && due.delete(id))
                    run();
    };
    window.__broker.isPaused = true;
    addEventListener('pointerdown', () => window.dispatchEvent(new Event('focus')), { once: true });
    addEventListener('touchend', () => { window.__letGo = true; window.__runDue(); }, { once: true });
}"""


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
        self.context = None
        self.errors = []

    def tearDown(self):
        if self.context:
            self.context.close()
        self.assertEqual(self.errors, [])

    def open(self, has_touch=False):
        """The Memory page, drawn, with its clock stopped, and marked: one drawn anew has no mark."""
        if self.context:
            self.context.close()
        self.context = self.browser.new_context(viewport={'width': 1280, 'height': 844}, reduced_motion='reduce', has_touch=has_touch)
        self.page = self.context.new_page()
        self.page.set_default_timeout(6000)
        self.page.on('pageerror', lambda e: self.errors.append(str(e)))
        self.page.goto(f'{self.site}/empty')
        welcome = self.page.evaluate(WELCOME)
        self.page.clock.install()
        self.page.add_init_script(BROKER.replace('WELCOME_HERE', json.dumps(welcome)))
        self.page.goto(f'{self.site}/index.html#hatchling-ui={TOKEN}')
        expect(self.page.locator('.give-file-button')).to_be_visible()
        self.page.evaluate("location.hash = '#memory'")
        expect(self.page.locator('[id="memory-forget-user/a"]')).to_be_visible()
        # A minute on, so that it isn't past already on a slow computer, and what was still to be drawn is.
        self.page.clock.pause_at(self.page.evaluate('() => new Date(Date.now() + 60000).toISOString()'))
        self.page.clock.run_for(1000)
        self.page.evaluate("() => { document.querySelector('.memory-page').dataset.was = 'here'; }")

    def test_where_a_schedules_run_got_to_is_text_and_goes_with_clear_note(self):
        """The agent wrote it, so nothing in it does anything. Cleared, it's gone, and the keyboard is at its card."""
        self.context = self.browser.new_context(viewport={'width': 390, 'height': 844}, reduced_motion='reduce')
        self.page = self.context.new_page()
        self.page.set_default_timeout(6000)
        self.page.on('pageerror', lambda e: self.errors.append(str(e)))
        self.page.goto(f'{self.site}/empty')
        welcome = self.page.evaluate(WELCOME)
        self.page.add_init_script(BROKER.replace('WELCOME_HERE', json.dumps(welcome)) + NOTES)
        self.page.goto(f'{self.site}/index.html#hatchling-ui={TOKEN}')
        expect(self.page.locator('.give-file-button')).to_be_visible()
        self.page.evaluate("location.hash = '#schedule'")
        card = self.page.locator('#schedule-card-sch-1')
        expect(card).to_contain_text('A run stopped before it was finished. This is how far it got, in the agent’s words.')
        note = card.locator('.job-note-text')
        expect(note).to_have_text('Done: page 1. <img src=x onerror="window.__ran = 1"> [Left](https://a.example)')
        self.assertEqual(note.evaluate('node => [...node.querySelectorAll("*")].map(one => one.tagName).join()'), 'BDI')
        self.assertFalse(self.page.evaluate('document.documentElement.scrollWidth > innerWidth'), 'the page goes past its side')
        clear = card.get_by_role('button', name='Clear note of Read the pages', exact=True)
        clear.focus()
        # A press counts once the button has stood there for half a second.
        self.page.wait_for_timeout(600)
        self.page.keyboard.press('Enter')
        expect(note).to_have_count(0)
        expect(card).to_contain_text('Read the pages')
        expect(card).to_be_focused()
        self.assertEqual(self.page.evaluate('window.__cleared'), ['sch-1'])
        self.assertIsNone(self.page.evaluate('window.__ran ?? null'))

    def control(self, which):
        return self.page.get_by_role('switch', name='Keep what you tell it automatically') if which == 'switch' else self.page.get_by_role('button', name='Add a note')

    def is_drawn_anew(self):
        return self.page.locator('.memory-page').count() == 1 and self.page.locator('.memory-page[data-was]').count() == 0

    def was_clicked(self, which):
        return self.page.evaluate('() => window.__broker.set.join()') == 'ask' if which == 'switch' else self.page.locator('dialog[open]').count() == 1

    def is_clicked(self, control, by, repeats=0):
        """Whether `control`, held down `by` a key or the mouse as something happens, is clicked once it's let go."""
        self.open()
        page = self.page
        pressed = self.control(control)
        pressed.focus()
        if by == 'mouse':
            pressed.hover()
        page.keyboard.down('Space') if by == 'key' else page.mouse.down()
        page.evaluate('() => window.__broker.happens()')
        # Long enough for the page to be drawn anew, and not for it to stop waiting.
        page.clock.run_for(300)
        for _ in range(repeats):
            page.keyboard.down('Space')
            page.clock.run_for(200)
        page.keyboard.up('Space') if by == 'key' else page.mouse.up()
        page.clock.run_for(300)
        # What happened meanwhile was drawn, then or since: without that, nothing was tried.
        self.assertTrue(self.is_drawn_anew(), f'{by} on a {control}')
        return self.was_clicked(control)

    def test_198_a_press_isnt_lost_when_the_page_is_drawn_anew_meanwhile(self):
        lost = [f'{by} on a {control}' for control in ('switch', 'button') for by in ('key', 'mouse') if not self.is_clicked(control, by)]
        self.assertEqual(lost, [])

    def test_199_nor_is_one_held_for_longer_than_the_page_waits(self):
        # A held key repeats, and so presses the control that was drawn meanwhile. This was so before #1462 too: it's
        # here so that what waits for a release doesn't break it.
        lost = [control for control in ('switch', 'button') if not self.is_clicked(control, 'key', repeats=10)]
        self.assertEqual(lost, [])

    def test_200_a_release_that_never_comes_doesnt_stop_the_page(self):
        self.open()
        self.page.get_by_role('button', name='Add a note').focus()
        self.page.keyboard.down('Space')
        self.page.evaluate('() => window.__broker.happens()')
        self.page.clock.run_for(900)
        self.assertFalse(self.is_drawn_anew(), 'it waits for the release')
        self.page.clock.run_for(200)
        self.assertTrue(self.is_drawn_anew(), 'for a second at most')

    def test_201_a_tap_clicks_what_it_was_put_on_though_the_page_could_be_drawn_before_its_click(self):
        lost = []
        for control in ('switch', 'button'):
            self.open(has_touch=True)
            box = self.control(control).bounding_box()
            self.page.evaluate(BETWEEN)
            self.page.touchscreen.tap(box['x'] + box['width'] / 2, box['y'] + box['height'] / 2)
            self.page.evaluate('() => window.__runDue()')
            self.assertEqual((self.page.evaluate('() => window.__letGo'), self.is_drawn_anew(), self.page.locator('.pause-notice').count()), (True, True, 1), control)
            if not self.was_clicked(control):
                lost.append(control)
        self.assertEqual(lost, [])


if __name__ == '__main__':
    unittest.main(verbosity=2)
