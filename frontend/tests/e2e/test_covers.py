"""The SOUL and MEMORY covers and the MEMORY file (#1377), in a real browser: how large they are, that
they drift and when they're still, that their words can be read on every pixel drawn, and the owner's
memory opened over the page and put beside the chat, over a stand-in for a real Hatchling."""
import base64
import os
from pathlib import Path
import shutil
import unittest
from playwright.sync_api import sync_playwright, expect

ROOT = Path(__file__).resolve().parents[2]
MADE = 'const disposeAgentControl'
# Connected, two memories kept: what's asked of the stand-in, and `__keep` to keep others.
CONNECTED = """() => {
    const app = window.__app, asked = window.__asked = [], from = { m1: 'Asked to remember in your chat', m2: 'Approved by you', m3: 'Written by you in your MEMORY file' };
    let kept = [['m1', 'Lives in York.'], ['m2', 'Has a cat called Pepper.']];
    const file = () => ({ text: `# Memory\\n\\n## About you\\n\\n${kept.map(([id, body]) => `- ${body} <!-- m:user/${id} -->\\n`).join('')}`, version: JSON.stringify(kept) });
    const listed = () => { app.adapter.state.memory = kept.map(([id, body]) => ({ id: `user/${id}`, kind: 'memory', title: body, body, date: '', closeness: 0 })); };
    window.__keep = next => { kept = next; listed(); app.render(); };
    app.adapter.state.mode = 'live';
    app.adapter.memoryDetails = {
        newest: () => 'Dec 20, 2026', listed: () => 'read', of: id => ({ origin: from[id.slice(5)], kind: 'About you' }), retry: async () => {}, opened: async () => {},
        readDocument: async () => ({ kind: 'read', ...file() }),
        saveDocument: async (text, version, confirm) => {
            asked.push([text, confirm]);
            if (!confirm)
                return { kind: 'would', kept: 1, changed: 0, forgotten: 0 };
            kept = [...kept, ['m3', 'Rook is the dog.']];
            listed();
            return { kind: 'saved', kept: 1, changed: 0, forgotten: 0, ...file() };
        },
    };
    listed();
    app.render();
}"""
PANEL = "() => { window.__app.ui.contextOpen = true; window.__app.ui.contextTab = 'identity'; window.__app.render(); }"
# The drifting shapes' animations, kept hold of: those of a cover that's gone can't be found on the page.
HOLD = "() => { window.__drifts = document.getAnimations().filter(found => found.effect.target?.classList.contains('cover-shape')); return window.__drifts.length; }"
ALL = "state => window.__drifts.every(drift => drift.playState === state)"
LIGHTS = "() => document.getAnimations().filter(found => found.effect.target?.classList.contains('cover-light'))"
# White's least contrast on a picture of a cover, but for its rounded corners, with the panel in them.
LEAST = """async ([picture, radius]) => {
    const image = new Image();
    image.src = `data:image/png;base64,${picture}`;
    await image.decode();
    const { width, height } = image, canvas = Object.assign(document.createElement('canvas'), { width, height }), pen = canvas.getContext('2d');
    pen.drawImage(image, 0, 0);
    const { data } = pen.getImageData(0, 0, width, height), linear = part => part <= 0.04045 ? part / 12.92 : ((part + 0.055) / 1.055) ** 2.4;
    let least = [Infinity];
    for (let y = 1; y < height - 1; y++)
        for (let x = 1; x < width - 1; x++) {
            const across = Math.max(radius - x, x - (width - 1 - radius), 0), down = Math.max(radius - y, y - (height - 1 - radius), 0);
            if (Math.hypot(across, down) > radius - 2)
                continue;
            const at = 4 * (y * width + x), [r, g, b] = [0, 1, 2].map(part => linear(data[at + part] / 255)), ratio = 1.05 / (0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05);
            if (ratio < least[0])
                least = [ratio, x, y];
        }
    return least;
}"""


class CoverTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.playwright = sync_playwright().start()
        executable = os.environ.get('CHROMIUM_PATH') or shutil.which('chromium') or shutil.which('chromium-browser')
        cls.browser = cls.playwright.chromium.launch(**({'executable_path': executable} if executable else {}), headless=True, args=['--no-sandbox'])
        html = (ROOT / 'dist' / 'hatchling-standalone.html').read_text(encoding='utf-8')
        if html.count(MADE) != 1:
            raise AssertionError('the app is made somewhere else now')
        cls.html = html.replace(MADE, 'window.__app = app;\n' + MADE)

    @classmethod
    def tearDownClass(cls):
        cls.browser.close()
        cls.playwright.stop()

    def setUp(self):
        self.errors = []

    def tearDown(self):
        self.assertEqual(self.errors, [])

    def open(self, width=1400, height=1000, motion='no-preference', connected=False):
        # The page's policy names its script by hash, and this one was changed to be reached.
        context = self.browser.new_context(viewport={'width': width, 'height': height}, color_scheme='dark', reduced_motion=motion, bypass_csp=True)
        self.addCleanup(context.close)
        self.page = context.new_page()
        self.page.set_default_timeout(8000)
        self.page.on('pageerror', lambda error: self.errors.append(str(error)))
        self.page.set_content(self.html, wait_until='domcontentloaded', timeout=30000)
        self.page.wait_for_function("() => document.querySelector('#message-input') !== null")
        if connected:
            self.page.evaluate(CONNECTED)
        self.page.evaluate(PANEL)

    def until(self, state):
        self.page.wait_for_function(ALL, arg=state)

    def open_file(self):
        self.page.get_by_role('button', name='Open MEMORY', exact=True).click()
        return self.page.get_by_role('dialog', name='MEMORY.md', exact=True)

    def test_the_covers_are_as_large_as_they_were_drawn(self):
        for width in (1400, 390):
            for size, scale in (('comfortable', 1), ('compact', 1), ('large', 1.12)):
                self.open(width)
                self.page.evaluate("size => { window.__app.adapter.state.settings.interfaceSize = size; window.__app.render(); }", size)
                for kind in ('soul', 'memory'):
                    cover = self.page.locator(f'.cover-{kind}')
                    found = cover.evaluate("""cover => {
                        const px = sought => parseFloat(getComputedStyle(cover.querySelector(sought)).fontSize), box = cover.getBoundingClientRect();
                        return [box.width, box.height, px('strong'), px('.cover-heading > span'), px('time'), cover.querySelector('svg').getBoundingClientRect().width];
                    }""")
                    for was, drawn in zip(found, (190, 170, 20, 13, 17, 24)):
                        self.assertAlmostEqual(was, drawn * scale, delta=0.6, msg=f'{kind}, {size}, {width}: {found}')
                self.assertTrue(self.page.evaluate("() => { const body = document.querySelector('.context-body'); return body.scrollWidth <= body.clientWidth; }"), f'{size}, {width}')

    def test_the_covers_drift_through_every_redraw(self):
        self.open()
        self.page.wait_for_function(f'() => ({HOLD})() === 3')
        self.until('running')
        # Somewhere of its own, so one that began again would be told apart.
        places = self.page.evaluate("() => window.__drifts.map(drift => { drift.currentTime = 9000; return getComputedStyle(drift.effect.target).transform; })")
        self.page.evaluate("() => { for (let n = 0; n < 5; n++) window.__app.render(); }")
        went = self.page.evaluate("""() => {
            const now = document.getAnimations();
            return window.__drifts.map(drift => [now.includes(drift), drift.effect.target.isConnected, drift.currentTime >= 9000]);
        }""")
        self.assertEqual(went, [[True, True, True]] * 3)
        self.until('running')
        self.assertEqual(self.page.evaluate("() => window.__drifts.map((drift, at) => { drift.currentTime = 0; return getComputedStyle(drift.effect.target).transform; })").count('none'), 0)
        self.assertNotEqual(places, self.page.evaluate("() => window.__drifts.map(drift => getComputedStyle(drift.effect.target).transform)"))

    def test_the_covers_are_still_while_nobody_sees_them(self):
        self.open(connected=True)
        self.page.wait_for_function(f'() => ({HOLD})() >= 1')
        self.until('running')
        shut = "() => { window.__app.ui.contextOpen = false; window.__app.render(); }"
        away = "hidden => { Object.defineProperty(document, 'hidden', { configurable: true, get: () => hidden }); document.dispatchEvent(new Event('visibilitychange')); }"
        for leave, given, back, again in ((shut, None, PANEL, None), (away, True, away, False)):
            self.page.evaluate(leave, given)
            self.until('paused')
            self.page.evaluate(back, again)
            self.until('running')
        # The file over the page.
        dock = self.open_file()
        expect(dock).to_be_visible()
        self.until('paused')
        self.page.keyboard.press('Escape')
        self.until('running')
        self.page.emulate_media(reduced_motion='reduce')
        self.until('paused')

    def test_light_crosses_the_cover_once_when_the_file_changed(self):
        self.open(connected=True)
        self.page.wait_for_function(f'() => ({HOLD})() >= 1')
        self.until('running')
        over = f'() => {{ ({LIGHTS})().forEach(light => light.finish()); window.__app.render(); return ({LIGHTS})().length; }}'
        # The file was the demo's until it was connected.
        self.assertEqual(self.page.evaluate(over), 0)
        self.page.evaluate("() => { window.__keep([['m1', 'Lives in Leeds.']]); window.__app.render(); }")
        self.assertEqual(self.page.evaluate(f'() => ({LIGHTS})().map(light => [light.effect.getComputedTiming().iterations, light.effect.getKeyframes().length])'), [[1, 2]])
        self.assertEqual(self.page.evaluate(over), 0)

    def test_the_words_can_be_read_on_every_pixel_wherever_the_shapes_are(self):
        # Asked for less motion, the shapes stay where they're put.
        self.open(motion='reduce')
        self.page.wait_for_function(f'() => ({HOLD})() === 3')
        self.until('paused')
        self.page.add_style_tag(content='.cover-heading, .cover-footer { visibility: hidden; }')
        found = {}
        for kind, lights in (('soul', (-20, 60, 140)), ('memory', (-20, 60, 140))):
            cover = self.page.locator(f'.cover-{kind}')
            cover.scroll_into_view_if_needed()
            count = cover.evaluate("cover => window.__drifts.filter(drift => cover.contains(drift.effect.target)).length")
            places = [(one, other) for one in range(5) for other in (range(5) if count == 2 else (0,))]
            for place in places:
                for light in ((None, *lights) if place in ((0, 0), (4, 4), (4, 0)) else (None,)):
                    cover.evaluate("""(cover, [place, light]) => {
                        window.__drifts.filter(drift => cover.contains(drift.effect.target)).forEach((drift, at) => { drift.currentTime = drift.effect.getTiming().duration * place[at] / 4; });
                        const lit = cover.querySelector('.cover-light').style;
                        lit.opacity = light === null ? '' : '1';
                        lit.transform = light === null ? '' : `translateX(${light}px) rotate(18deg)`;
                    }""", [place, light])
                    least = self.page.evaluate(LEAST, [base64.b64encode(cover.screenshot()).decode(), 26])
                    found[f'{kind}, {place}, light {light}'] = least
        worst = sorted(found.items(), key=lambda item: item[1][0])
        print('\nthe least contrast, by place:', worst[:3])
        self.assertGreaterEqual(worst[0][1][0], 4.5, worst[:5])

    def test_the_memory_file_opens_over_the_page_and_goes_beside_the_chat(self):
        self.open(motion='reduce', connected=True)
        # Nothing stands behind these yet when connected.
        expect(self.page.get_by_role('button', name='Open SOUL', exact=True)).to_have_count(0)
        expect(self.page.locator('.identity-card').get_by_role('button')).to_have_count(0)
        dock = self.open_file()
        box = self.page.evaluate("""() => {
            const { left, right, width } = document.querySelector('.memory-file-dock').getBoundingClientRect(), column = document.querySelector('.memory-file-dock .editor-reading-column').getBoundingClientRect();
            return { left, right, width, off: (column.left + column.right) / 2 - (left + right) / 2, rail: document.querySelector('.icon-rail').getBoundingClientRect().right };
        }""")
        self.assertAlmostEqual(box['right'], 1400, delta=1)
        self.assertAlmostEqual(box['left'], box['rail'], delta=2)
        self.assertLess(abs(box['off']), 10)
        expect(dock.locator('.document-about')).to_contain_text('About this file. This is your memory')
        expect(dock.locator('.document-about')).to_contain_text('You can change it here')
        expect(dock.locator('.document-about')).to_contain_text('This note is not part of the file.')
        expect(dock.locator('.editor-reading-column > .markdown li')).to_have_count(2)
        expect(dock.locator('.memory-origin')).to_have_text(['Asked to remember in your chat', 'Approved by you'])
        beside = dock.get_by_role('button', name='Restore split view', exact=True)
        beside.focus()
        self.page.keyboard.press('Enter')
        self.assertLess(dock.evaluate('dock => dock.getBoundingClientRect().width'), 1000)
        self.page.locator('#message-input').fill('Beside the file')
        expect(self.page.locator('#message-input')).to_have_value('Beside the file')
        dock.get_by_role('button', name='Expand artifact', exact=True).click()
        self.assertAlmostEqual(dock.evaluate('dock => dock.getBoundingClientRect().left'), box['left'], delta=2)

    def test_the_memory_file_is_written_over_the_page(self):
        self.open(motion='reduce', connected=True)
        dock = self.open_file()
        dock.locator('.document-format-toolbar').get_by_role('button', name='Edit document', exact=True).click()
        field = dock.get_by_role('textbox', name='MEMORY', exact=True)
        field.fill(field.input_value() + '- Rook is the dog.\n')
        dock.get_by_role('button', name='Save document', exact=True).click()
        self.page.get_by_role('dialog', name='Save your memory?', exact=True).get_by_role('button', name='Save', exact=True).click()
        expect(dock.locator('.memory-origin')).to_have_text(['Asked to remember in your chat', 'Approved by you', 'Written by you in your MEMORY file'])
        self.assertEqual(self.page.evaluate('() => window.__asked.map(([, confirm]) => confirm)'), [False, True])

    def test_on_a_phone_the_memory_file_has_no_control_to_put_it_beside_the_chat(self):
        self.open(390, 844, motion='reduce', connected=True)
        dock = self.open_file()
        expect(dock.get_by_role('button', name='Close MEMORY.md', exact=True)).to_be_visible()
        expect(dock.locator('.dock-header-actions > [aria-pressed]')).to_be_hidden()
        self.assertEqual(dock.evaluate('dock => [dock.getBoundingClientRect().left, dock.getBoundingClientRect().width, dock.scrollWidth <= dock.clientWidth]'), [0, 390, True])


if __name__ == '__main__':
    unittest.main(verbosity=2)
