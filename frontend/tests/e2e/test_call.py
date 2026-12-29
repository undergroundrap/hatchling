"""A call's note (WO-049), in a real browser over a stand-in call: while the microphone
is open it's in sight and works, whatever lies over the page, and it looks like what the
call is doing (#1376)."""
import os
from pathlib import Path
import shutil
import unittest
from playwright.sync_api import sync_playwright, expect

ROOT = Path(__file__).resolve().parents[2]
MADE = 'const disposeAgentControl'
CALL = """() => {
    const app = window.__app, asked = window.__asked = [];
    window.__level = 0;
    window.__reads = 0;
    let view = { kind: 'on', phase: 'listening', muted: false, unsent: null };
    window.__call = next => { view = next.kind === 'over' ? next : { ...view, ...next }; app.render(); };
    app.adapter.call = {
        takes: () => true, current: () => view, start: () => asked.push('start'),
        mute: muted => { asked.push(muted ? 'mute' : 'unmute'); window.__call({ muted }); },
        hush: () => asked.push('hush'), end: () => { asked.push('end'); window.__call({ kind: 'over', detail: 'The call is over.', asked: true }); },
        dismiss: () => { asked.push('dismiss'); view = { kind: 'none' }; app.render(); },
        level: () => { window.__reads++; return window.__level; },
    };
    app.render();
}"""
# Over the whole page, with a last control to reach.
DOCUMENT = """() => {
    const last = Object.assign(document.createElement('button'), { id: 'last', textContent: 'Last' });
    const long = Object.assign(document.createElement('div'), { style: 'height: 1500px' });
    const body = document.createElement('div');
    body.append(long, last);
    window.__app.dock.open('A document', body, '', undefined, { expanded: true });
}"""

# How far the chat is from its end, as the next frame is painted: read in that frame, once it's laid out and the app has
# looked at it, which it does first, by an observer made before this one. Read after the frame, a page that slides may be
# laid out a step further than any frame it's painted in, before the app can look (#1438).
LEFT = """async () => {
    const corner = document.createElement('i');
    corner.style.cssText = 'position: fixed; width: 1px; height: 1px';
    document.body.append(corner);
    const left = await new Promise(done => new ResizeObserver((_, watching) => {
        watching.disconnect();
        const chat = document.querySelector('.chat-scroll');
        done(Math.round(chat.scrollHeight - chat.scrollTop - chat.clientHeight));
    }).observe(corner));
    corner.remove();
    return left;
}"""
# Asks `change` of the page, draws it again if `again`, and holds the slide that starts, for the test to move it on by hand: how
# many widths it's seen at isn't left to how fast the page is.
HOLD = """async ([change, again]) => {
    (0, eval)(`(${change})`)();
    if (again)
        window.__app.render();
    const app = document.querySelector('#app');
    for (const until = performance.now() + 5000; performance.now() < until; await new Promise(requestAnimationFrame)) {
        window.__slide = app.getAnimations().find(one => one.transitionProperty === 'width');
        if (window.__slide)
            return window.__slide.pause();
    }
    throw new Error('nothing slides');
}"""
# A part of that slide, and how far the chat is from its end in the very frame it's painted so.
SLIDE = f"""part => {{
    const {{ __slide: slide }} = window;
    part < 1 ? slide.currentTime = part * slide.effect.getTiming().duration : slide.finish();
    return ({LEFT})();
}}"""
# Asks `change` of a page that's behind: after each frame it's busy for as long as two, and then laid out before the next. Says
# how far the chat was from its end at most, in the frames that were painted and as read between them, and how wide it was.
BEHIND = """async change => {
    const look = () => { const chat = document.querySelector('.chat-scroll'); return { left: Math.round(chat.scrollHeight - chat.scrollTop - chat.clientHeight), width: chat.clientWidth }; };
    const task = () => new Promise(done => { const later = new MessageChannel(); later.port1.onmessage = done; later.port2.postMessage(0); });
    const corner = document.createElement('i'), painted = [], between = [], { width } = look();
    corner.style.cssText = 'position: fixed; width: 1px; height: 1px';
    document.body.append(corner);
    // Made after the app's own, so it's told after the app has looked, in the same frame.
    const watching = new ResizeObserver(() => { painted.push(look()); });
    watching.observe(corner);
    (0, eval)(`(${change})`)();
    for (const until = performance.now() + 700; performance.now() < until || between.length < 9;) {
        await new Promise(requestAnimationFrame);
        corner.style.width = corner.style.width === '1px' ? '2px' : '1px';
        await task();
        for (const free = performance.now() + 33; performance.now() < free;);
        await task();
        between.push(look());
    }
    watching.disconnect();
    corner.remove();
    const most = all => Math.max(...all.map(({ left }) => left));
    return { painted: most(painted), between: most(between), widths: new Set([width, ...painted.map(one => one.width)]).size };
}"""
# The agent says something more.
SAY = """words => {
    const app = window.__app, all = app.adapter.state.messages;
    all.push({ ...all.findLast(message => message.chatId === app.ui.chatId && message.role === 'agent' && message.kind === 'text'), id: `said-${all.length}`, text: words });
    app.render();
    if (!document.querySelector('.chat-scroll').textContent.includes(words.trim()))
        throw new Error('nothing new was said');
}"""
# The first word in sight, of those that are numbered, or how far under the chat's top `word` is.
WORD = """word => {
    const chat = document.querySelector('.chat-scroll'), edge = chat.getBoundingClientRect().top;
    const walk = document.createTreeWalker(chat, NodeFilter.SHOW_TEXT), range = document.createRange();
    while (walk.nextNode())
        for (const found of walk.currentNode.data.matchAll(/n\\d+n/g)) {
            range.setStart(walk.currentNode, found.index);
            range.setEnd(walk.currentNode, found.index + found[0].length);
            const place = range.getBoundingClientRect();
            if (word === null ? place.bottom > edge : found[0] === word)
                return word === null ? found[0] : place.top - edge;
        }
    throw new Error(`no ${word}`);
}"""

# Where the call and its parts are, and the words and controls of the page it lies over.
LOOK = """() => {
    const note = document.querySelector('.call-note'), box = node => { const { left, top, right, bottom, width, height } = node.getBoundingClientRect(); return { left, top, right, bottom, width, height }; };
    const mine = box(note), covered = [], meets = (one, other) => one.left < other.right - 1 && other.left < one.right - 1 && one.top < other.bottom - 1 && other.top < one.bottom - 1;
    const look = (node, rects, what) => {
        if (note.contains(node) || !node.checkVisibility({ visibilityProperty: true, opacityProperty: true }))
            return;
        // What's scrolled out of its own box is out of sight there already.
        const boxes = [];
        for (let around = node; around; around = around.parentElement)
            if (getComputedStyle(around).overflow !== 'visible')
                boxes.push(box(around));
        if ([...rects].some(rect => rect.width > 1 && meets(rect, mine) && boxes.every(outer => meets(rect, outer))))
            covered.push(what.trim().slice(0, 40));
    };
    const words = document.createTreeWalker(document.querySelector('#app'), NodeFilter.SHOW_TEXT), range = document.createRange();
    while (words.nextNode())
        if (words.currentNode.data.trim()) {
            range.selectNodeContents(words.currentNode);
            look(words.currentNode.parentElement, range.getClientRects(), words.currentNode.data);
        }
    for (const control of document.querySelectorAll('#app :is(button, input, textarea, a[href])'))
        look(control, [control.getBoundingClientRect()], control.ariaLabel ?? control.id);
    const beside = sought => { const node = document.querySelector(sought); return node && box(node); };
    return {
        form: note.dataset.form, note: mine, covered, ring: box(note.querySelector('.call-ring')), panel: beside('.context-panel'), document: beside('.artifact-dock'),
        buttons: Object.fromEntries([...note.querySelectorAll('.call-control')].map(node => [node.id, box(node)])), window: { width: innerWidth, height: innerHeight },
    };
}"""
# The ring as it's drawn, without its colour, and the colour.
RING = """() => {
    const ring = document.querySelector('.call-ring'), [outer, inner] = ['.call-ring-outer', '.call-ring-inner'].map(part => getComputedStyle(ring.querySelector(part)));
    return { state: ring.dataset.state, shape: [outer.strokeWidth, outer.strokeDasharray, outer.strokeLinecap, inner.display].join(), colour: outer.stroke, muted: ring.querySelector('.call-muted-mark') !== null };
}"""
STATES = (
    ({'phase': 'getting_ready'}, 'starting', 'ready'), ({'phase': 'listening'}, 'listening', 'Listening'), ({'phase': 'listening', 'muted': True}, 'muted', 'You’re muted'),
    ({'phase': 'working'}, 'working', 'Working on it'), ({'phase': 'speaking'}, 'speaking', 'Speaking'), ({'phase': 'speaking', 'muted': True}, 'speaking', 'Speaking. You’re muted.'),
)
# As long as what the broker can say wasn't sent: 16 KiB.
LONGEST = ('could you move the meeting with the design people to Thursday afternoon ' * 300)[:16 * 1024]
# The page, the window, and what's beside or over the page.
PLACES = (
    ('chat', 1160, 400, 'list panel'), ('chat', 1101, 400, 'document'), ('chat', 820, 400, 'list'), ('goals', 1020, 800, 'document'),
    ('chat', 1280, 800, ''), ('chat', 1280, 360, ''), ('chat', 1280, 250, ''), ('chat', 820, 1100, 'panel'), ('goals', 900, 300, ''), ('chat', 1280, 800, 'whole document'), ('chat', 640, 400, ''),
    ('chat', 390, 844, ''), ('chat', 390, 510, ''), ('chat', 390, 844, 'panel'), ('chat', 390, 844, 'document'), ('goals', 390, 844, ''), ('chat', 320, 400, ''),
)
# What of the call's ring and buttons isn't wholly in the window and in the note, or lies under something; and what the words' own place is like.
REACH = """() => {
    const note = document.querySelector('.call-note'), words = note.querySelector('.call-words'), wrong = [], outer = note.getBoundingClientRect();
    for (const sought of ['.call-ring', '#call-mute', '#call-hush', '#call-end']) {
        const node = note.querySelector(sought);
        if (!node)
            continue;
        const { left, top, right, bottom } = node.getBoundingClientRect();
        if (left < Math.max(0, outer.left) || top < Math.max(0, outer.top) || right > Math.min(innerWidth, outer.right) || bottom > Math.min(innerHeight, outer.bottom))
            wrong.push(`${sought} is cut off: ${[left, top, right, bottom].map(Math.round)}`);
        if (!node.contains(document.elementFromPoint((left + right) / 2, (top + bottom) / 2)))
            wrong.push(`${sought} is under something`);
    }
    if (note.scrollHeight > note.clientHeight + 1)
        wrong.push('the note itself scrolls');
    return { wrong, form: note.dataset.form, words: words.clientHeight, share: words.clientWidth / (note.clientWidth - 32), scrolls: words.scrollHeight > words.clientHeight, end: ['left', 'top'].map(side => Math.round(note.querySelector('#call-end').getBoundingClientRect()[side])) };
}"""
PANEL = "open => { window.__app.ui.contextOpen = open; window.__app.render(); }"
# How far the halo is from being still, and whether the ring turns.
MOVES = """() => {
    const halo = getComputedStyle(document.querySelector('.call-halo')), turning = document.getAnimations().filter(one => one.playState === 'running' && one.effect.target?.closest('.call-ring'));
    return { scale: halo.transform === 'none' ? 1 : new DOMMatrix(halo.transform).a, opacity: Number(halo.opacity), turns: turning.length };
}"""

# How thick the part of the ring is that's drawn for the owner. A browser may give a sum as calc(12px).
THICK = "() => { const ring = document.querySelector('.call-ring'); return Number(/[\\d.]+/.exec(getComputedStyle(ring.querySelector(ring.dataset.timed === undefined ? '.call-ring-outer' : '.call-ring-done')).strokeWidth)[0]); }"

class CallTests(unittest.TestCase):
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
        self.open('reduce')

    def open(self, motion):
        # The page's policy names its script by hash, and this one was changed to be reached.
        self.context = self.browser.new_context(viewport={'width': 1400, 'height': 900}, reduced_motion=motion, bypass_csp=True)
        self.page = self.context.new_page()
        self.page.set_default_timeout(6000)
        self.errors = []
        self.page.on('pageerror', lambda e: self.errors.append(str(e)))
        self.page.set_content(self.html, wait_until='domcontentloaded', timeout=30000)
        expect(self.page.locator('#message-input')).to_be_visible()
        self.page.evaluate(CALL)

    def tearDown(self):
        self.context.close()
        self.assertEqual(self.errors, [])

    def drawn(self, frames):
        self.page.evaluate('frames => new Promise(done => { const next = left => left ? requestAnimationFrame(() => next(left - 1)) : done(); next(frames); })', frames)

    def moves(self, how):
        self.page.wait_for_function(f'() => {{ const now = ({MOVES})(); return {how}; }}')

    def told(self, **view):
        self.page.evaluate('view => window.__call(view)', view)

    def asked(self):
        return self.page.evaluate('() => window.__asked.splice(0)')

    def focused(self):
        return self.page.evaluate('() => document.activeElement.id')

    def mutes(self):
        # The words that say the microphone is open, and each button, from end to end.
        hidden = self.page.evaluate("""() => ['.call-note [role=status]', '#call-mute', '#call-end'].filter(sought => {
            const box = document.querySelector(sought).getBoundingClientRect();
            return ![box.left + 2, box.right - 2].every(x => document.elementFromPoint(x, box.y + box.height / 2)?.closest('.call-note'));
        })""")
        self.assertEqual(hidden, [])
        # A click goes to what's on top: one that lands elsewhere times out.
        self.page.locator('#call-mute').click()
        self.page.locator('#call-mute').click()
        self.assertEqual(self.asked(), ['mute', 'unmute'])
        self.assertEqual(self.page.locator('.call-note').count(), 1)

    def test_nothing_covers_the_note(self):
        self.mutes()
        self.page.evaluate(DOCUMENT)
        self.mutes()
        self.page.evaluate('() => window.__app.dock.close()')
        self.mutes()
        self.page.set_viewport_size({'width': 390, 'height': 800})
        for panels in ({'navOpen': False, 'contextOpen': False}, {'navOpen': True, 'contextOpen': False}, {'navOpen': False, 'contextOpen': True}):
            self.page.evaluate('panels => { Object.assign(window.__app.ui, panels); window.__app.render(); }', panels)
            for panel, open_ in (('.navigation-panel', panels['navOpen']), ('.context-panel', panels['contextOpen'])):
                self.assertEqual(self.page.locator(panel).count(), int(open_))
            self.mutes()
        self.page.evaluate('() => { window.__app.ui.contextOpen = false; window.__app.render(); }')
        self.page.evaluate("() => { window.__app.navigate('goals'); window.__app.ui.pageNavOpen = true; window.__app.render(); }")
        expect(self.page.locator('.navigation-panel')).to_be_visible()
        self.mutes()

    def test_where_the_call_is_at_each_size(self):
        cases = (
            (1280, 800, None, 'card'), (1280, 800, 'panel', 'card'), (1280, 800, 'document', 'card'), (1280, 800, 'whole document', 'row'),
            (820, 1100, None, 'card'), (820, 1100, 'panel', 'card'), (820, 1100, 'document', 'row'),
            (390, 844, None, 'top'), (390, 844, 'panel', 'row'), (390, 844, 'document', 'row'), (667, 375, None, 'row'),
        )
        for width, height, over, form in cases:
            with self.subTest(width=width, over=over):
                self.page.set_viewport_size({'width': width, 'height': height})
                self.page.evaluate('list => { window.__app.ui.navOpen = list; }', width > 1000)
                self.page.evaluate(PANEL, over == 'panel')
                if over in ('document', 'whole document'):
                    self.page.evaluate(DOCUMENT if over == 'whole document' else DOCUMENT.replace('true', 'false'))
                for unsent in (None, 'some words that were heard and not sent, long enough to take a few lines'):
                    self.told(phase='speaking', muted=False, unsent=unsent)
                    self.page.wait_for_timeout(50)
                    look = self.page.evaluate(LOOK)
                    self.assertEqual(look['form'], form)
                    self.assertGreaterEqual(min(look['note']['left'], look['note']['top']), 0)
                    self.assertLessEqual(look['note']['right'], width)
                    self.assertLessEqual(look['note']['bottom'], height)
                    self.assertEqual(list(look['buttons']), ['call-mute', 'call-hush', 'call-end'])
                    for name, button in look['buttons'].items():
                        self.assertGreaterEqual(min(button['width'], button['height']), 44, name)
                    # Over a page that lies under something else already, or the foot of what can be scrolled clear of it.
                    if form != 'row' and not (width == 820 and over == 'panel'):
                        self.assertEqual(look['covered'], [])
                    if form == 'card':
                        self.assertGreater(look['ring']['width'], 100)
                        self.assertGreater(look['buttons']['call-mute']['top'], look['ring']['bottom'])
                        beside = {'panel': look['panel'], 'document': look['document']}.get(over)
                        edge = beside['left'] if beside else width
                        self.assertLessEqual(look['note']['right'], edge)
                        self.assertGreater(look['note']['right'], edge - 24)
                        self.assertLess(look['note']['top'], 24)
                    if form == 'top':
                        middle = (look['note']['left'] + look['note']['right']) / 2
                        self.assertAlmostEqual((look['ring']['left'] + look['ring']['right']) / 2, middle, delta=1)
                        self.assertGreater(look['ring']['width'], 60)
                        self.assertLess(look['ring']['top'], 24)
                self.told(phase='listening', unsent=None)
                self.mutes()
                self.page.evaluate('() => window.__app.dock.close()')
                self.page.evaluate(PANEL, False)

    def test_the_card_covers_no_words_of_any_page(self):
        for width in (1280, 820):
            self.page.set_viewport_size({'width': width, 'height': 800})
            self.page.evaluate(PANEL, False)
            for route in ('goals', 'library', 'feed', 'ideas', 'memory', 'schedule', 'notifications', 'search'):
                self.page.evaluate('route => window.__app.navigate(route)', route)
                self.page.wait_for_timeout(50)
                look = self.page.evaluate(LOOK)
                # A list beside the page can leave no room for the card.
                room = self.page.locator('main').evaluate('node => node.clientWidth')
                self.assertEqual((look['form'], look['covered']), ('card' if room >= 540 else 'row', []), (route, width))

    def test_no_button_moves_as_another_comes_and_goes(self):
        for width, over in ((1280, False), (390, False), (390, True)):
            self.page.set_viewport_size({'width': width, 'height': 844})
            self.page.evaluate(PANEL, over)
            self.told(phase='listening')
            before = self.page.evaluate(LOOK)['buttons']
            self.told(phase='speaking')
            after = self.page.evaluate(LOOK)['buttons']
            for name in ('call-mute', 'call-end'):
                self.assertEqual((before[name]['left'], before[name]['top']), (after[name]['left'], after[name]['top']), (width, over, name))

    def test_the_ring_shows_what_the_call_is_doing(self):
        for theme in ('dark', 'light'):
            self.page.evaluate('theme => { window.__app.adapter.state.settings.theme = theme; window.__app.render(); }', theme)
            shapes, colours = {}, {}
            for view, state, words in STATES:
                self.told(**{'muted': False, **view})
                ring = self.page.evaluate(RING)
                self.assertEqual((ring['state'], ring['muted']), (state, view.get('muted', False)))
                self.assertIn(words, self.page.locator('.call-note [role=status]').evaluate('node => node.textContent'))
                shapes[state], colours[state] = ring['shape'], ring['colour']
            self.assertEqual(len(set(shapes.values())), 5, shapes)
            self.assertEqual(len(set(colours.values())), 4, colours)

    def test_it_moves_with_the_sound_and_with_nothing_else(self):
        self.context.close()
        self.open('no-preference')
        self.page.evaluate("() => { window.__drawn = 0; new MutationObserver(all => { window.__drawn += all.length; }).observe(document.querySelector('#app'), { childList: true, subtree: true }); }")
        self.page.evaluate("() => { window.__call({ ready: { since: performance.now(), usual: 20000 } }); }")
        for phase in ('getting_ready', 'listening', 'speaking'):
            self.told(phase=phase)
            self.drawn(12)
            self.assertEqual(self.page.evaluate(MOVES), {'scale': 1, 'opacity': 0, 'turns': 0})
            thin = self.page.evaluate(THICK)
            self.page.evaluate('() => { window.__level = 1; window.__drawn = 0; }')
            self.moves('now.scale > 1.15')
            if phase != 'speaking':
                self.assertGreater(self.page.evaluate(THICK), thin + 3, 'the ring grows as the owner is heard')
            self.assertEqual(self.page.evaluate('() => window.__drawn'), 0)
            self.page.evaluate('() => { window.__level = 0; }')
            self.moves('now.scale === 1 && now.opacity === 0 && now.turns === 0')
        self.page.evaluate('() => { window.__level = 1; }')
        self.told(phase='working')
        self.assertEqual(self.page.evaluate(MOVES), {'scale': 1, 'opacity': 0, 'turns': 1})
        for quiet in ({'phase': 'listening', 'muted': True}, {'kind': 'over', 'detail': 'The call is over.', 'asked': True}):
            self.told(**quiet)
            self.page.evaluate('() => { window.__reads = 0; }')
            self.drawn(12)
            self.assertEqual(self.page.evaluate('() => window.__reads'), 0, quiet)

    def test_a_light_goes_round_while_the_agent_thinks_and_the_call_says_for_how_long(self):
        self.page.evaluate('''() => { const { state } = window.__app; state.threads.unshift({ ...state.threads[0], id: 'now', chatId: 'main', state: 'running', statusTitle: 'Thinking', startedAt: new Date(Date.now() - 65000).toISOString() }); }''')
        self.told(phase='working')
        self.assertRegex(self.page.locator('.call-doing').inner_text().strip(), r'^Thinking · 1 min \d+ s$')
        self.assertEqual(self.page.locator('.call-words [role=status]').inner_text().strip(), 'Working on it. You can keep talking.')
        comet = "() => { const seen = getComputedStyle(document.querySelector('.call-ring-comet')); return [seen.display, seen.stroke]; }"
        self.assertEqual(self.page.evaluate(comet), ['inline', 'none'])
        self.told(phase='listening')
        self.assertEqual(self.page.evaluate(comet)[0], 'none')
        self.assertEqual(self.page.locator('.call-doing').count(), 0)

    def test_the_ring_fills_as_the_call_gets_ready(self):
        full = "() => { const done = getComputedStyle(document.querySelector('.call-ring-done')); return done.display === 'none' ? null : parseFloat(done.strokeDasharray); }"
        for gone, least, most in ((0, 0, 20), (10000, 50, 75), (60000, 114, 114)):
            self.page.evaluate('gone => window.__call({ phase: "getting_ready", ready: { since: performance.now() - gone, usual: 20000 } })', gone)
            filled = self.page.evaluate(full)
            self.assertTrue(least <= filled <= most, (gone, filled))
        self.page.evaluate('() => window.__call({ ready: { since: performance.now(), usual: null } })')
        self.assertIsNone(self.page.evaluate(full), 'nobody knows how long it takes')
        self.page.evaluate('() => window.__call({ phase: "listening", ready: { since: 0, usual: 20000 } })')
        self.assertIsNone(self.page.evaluate(full), 'it is ready')

    def test_with_less_motion_the_ring_changes_and_nothing_moves(self):
        self.page.evaluate('() => { window.__level = 1; }')
        for view, state, _ in STATES:
            self.told(**{'muted': False, **view})
            self.page.wait_for_timeout(60)
            self.assertEqual(self.page.evaluate(RING)['state'], state)
            self.assertEqual(self.page.evaluate(MOVES), {'scale': 1, 'opacity': 0, 'turns': 0}, state)
        self.assertEqual(self.page.evaluate('() => window.__reads'), 0)

    def test_the_call_button_is_where_the_call_then_shows(self):
        self.page.evaluate("() => { window.__app.adapter.state.mode = 'live'; window.__app.ui.navOpen = false; window.__app.navigate('chat', 'main'); }")
        for width, within in ((1280, '.conversation-toolbar'), (820, '.conversation-toolbar'), (390, '.composer')):
            self.page.set_viewport_size({'width': width, 'height': 844})
            self.page.evaluate(PANEL, False)
            self.told(kind='none')
            self.assertEqual(self.page.locator('#call-start').count(), 1)
            self.assertEqual(self.page.locator(f'{within} > #call-start').count(), 1, width)
            button = self.page.locator('#call-start').bounding_box()
            self.page.locator('#call-start').click()
            self.assertEqual(self.asked(), ['start'])
            self.told(kind='on', phase='starting')
            self.assertEqual(self.page.locator('#call-start').count(), 0)
            if width > 800:
                note, middle = self.page.locator('.call-note').bounding_box(), button['x'] + button['width'] / 2
                self.assertTrue(note['x'] < middle < note['x'] + note['width'], width)
                self.assertLess(button['y'], note['y'] + note['height'])

    def test_the_picture_opens_the_panel_and_the_call_goes_on(self):
        for width in (1280, 820, 390):
            self.page.set_viewport_size({'width': width, 'height': 844})
            self.page.evaluate(PANEL, False)
            self.assertEqual(self.page.locator('.floating-agent-toggle').count(), 1, 'one picture, the call’s')
            self.page.locator('#call-picture').click()
            expect(self.page.locator('.context-panel')).to_be_visible()
            self.assertEqual(self.page.locator('#call-picture').count(), 0)
            self.mutes()
            self.page.locator('.context-close button').click()
            self.assertEqual(self.focused(), 'call-picture', width)
            for name in ('call-mute', 'call-end'):
                self.page.keyboard.press('Tab')
                self.assertEqual(self.focused(), name)

    def go(self, route, width, height, beside):
        self.page.evaluate('() => window.__app.dock.close()')
        self.page.set_viewport_size({'width': width, 'height': height})
        self.page.evaluate("""([route, list, panel]) => {
            const app = window.__app;
            app.state.settings.keepChatPanelVisible = list;
            Object.assign(app.ui, { navOpen: list, contextOpen: panel });
            app.navigate(route, route === 'chat' ? 'main' : undefined);
            app.render();
        }""", [route, 'list' in beside, 'panel' in beside])
        if 'document' in beside:
            self.page.evaluate(DOCUMENT if 'whole' in beside else DOCUMENT.replace('true', 'false'))
        self.page.wait_for_timeout(60)

    def test_the_buttons_are_in_sight_however_much_is_said(self):
        for place in PLACES:
            self.go(*place)
            for words in (LONGEST[:110], LONGEST[:400], LONGEST):
                for muted in (False, True):
                    self.told(phase='speaking', muted=muted, unsent=words)
                    reach = self.page.evaluate(REACH)
                    self.assertEqual(reach['wrong'], [], (place, len(words)))
                    self.assertGreaterEqual(reach['words'], 20, (place, len(words)))
                    self.assertGreaterEqual(reach['share'], .5, (place, 'the words are squeezed beside the buttons'))
            self.assertTrue(reach['scrolls'], place)
            self.told(phase='listening', muted=False, unsent=None)
            self.mutes()

    def test_hang_up_is_in_one_place_all_through_a_call(self):
        for place in PLACES:
            self.go(*place)
            ends = {}
            for phase in ('microphone', 'starting', 'getting_ready', 'listening', 'working', 'speaking'):
                for words in (None, LONGEST[:110]):
                    self.told(phase=phase, muted=False, unsent=words)
                    ends[f'{phase} {words is not None}'] = tuple(self.page.evaluate(REACH)['end'])
            self.assertEqual(len(set(ends.values())), 1, (place, ends))

    def test_the_words_stay_where_they_were_scrolled_to(self):
        top = '() => document.querySelector(".call-words").scrollTop'
        for place in PLACES:
            self.go(*place)
            self.told(phase='working', unsent=LONGEST)
            self.page.locator('.call-words').evaluate('node => { node.scrollTop = 60; }')
            for again in (lambda: self.page.evaluate(SAY, 'More.') if place[0] == 'chat' else None, lambda: self.told(phase='speaking'), lambda: self.told(muted=True), lambda: self.page.evaluate('() => window.__app.render()')):
                again()
                self.assertEqual(self.page.evaluate(top), 60, place)
            self.told(unsent='others ' * 300, muted=False)
            self.assertEqual(self.page.evaluate(top), 0, 'other words start at their top')

    def test_the_keyboard_reaches_words_that_scroll_and_passes_others(self):
        self.go('chat', 1160, 400, 'list panel')
        self.told(phase='speaking', unsent=LONGEST)
        self.page.locator('#call-end').focus()
        self.page.keyboard.press('Tab')
        self.assertEqual(self.focused(), 'call-words')
        self.told(phase='listening')
        self.assertEqual(self.focused(), 'call-words')
        self.told(unsent=None)
        self.page.locator('#call-end').focus()
        self.page.keyboard.press('Tab')
        self.assertNotEqual(self.focused(), 'call-words')

    def test_a_chat_list_over_the_page_does_not_cover_the_note(self):
        show = '([list, kept]) => { const app = window.__app; app.state.settings.keepChatPanelVisible = kept; app.ui.navOpen = list; app.render(); }'
        for width in (1024, 1184, 1384, 1624):
            self.page.set_viewport_size({'width': width, 'height': 800})
            for dragged in (240, 400):
                self.page.evaluate("width => document.documentElement.style.setProperty('--nav-width', `${width}px`)", dragged)
                for listed in (False, True, False, True):
                    # The note moves as the list comes and goes, and the keyboard with it.
                    self.page.locator('#call-mute').focus()
                    self.page.evaluate(show, [listed, False])
                    self.assertEqual(self.focused(), 'call-mute')
                self.mutes()
                self.page.evaluate(DOCUMENT.replace('true', 'false'))
                for kept in (False, True):
                    self.page.evaluate(show, [True, kept])
                    expect(self.page.locator('.navigation-panel')).to_be_visible()
                    self.mutes()
                self.page.evaluate(show, [False, True])
                self.mutes()
                self.page.evaluate('() => window.__app.dock.close()')

    def test_nothing_covers_it_as_a_document_closes(self):
        self.context.close()
        self.open('no-preference')
        for width in (1001, 1050, 1200, 1384, 1450):
            self.page.set_viewport_size({'width': width, 'height': 800})
            self.page.evaluate('() => { window.__app.ui.contextOpen = true; window.__app.render(); }')
            self.page.evaluate(DOCUMENT.replace('true', 'false'))
            self.page.wait_for_timeout(500)
            self.page.evaluate('() => window.__app.dock.close()')
            for _ in range(2):
                # The first is once the document has slid away.
                self.page.wait_for_timeout(400)
                self.mutes()
                note, composer = self.page.locator('.call-note').bounding_box(), self.page.locator('.composer').bounding_box()
                if width > 1100:
                    self.assertLessEqual(note['y'] + note['height'], composer['y'], width)

    def test_a_page_stays_where_it_was_read(self):
        self.page.set_viewport_size({'width': 900, 'height': 400})
        for route in ('goals', 'library'):
            self.page.evaluate('route => window.__app.navigate(route)', route)
            # The address changed, and it's drawn once more for that.
            self.page.evaluate('async () => { for (let n = 0; n < 3; n += 1) await new Promise(requestAnimationFrame); }')
            self.page.locator('main').evaluate("node => { node.append(Object.assign(document.createElement('div'), { style: 'height: 2000px' })); node.scrollTop = 120; }")
            self.assertEqual(self.page.locator('main').evaluate('node => node.scrollTop'), 120)
            self.told(phase='working')
            self.assertEqual(self.page.locator('main').evaluate('node => node.scrollTop'), 120, route)

    def test_another_list_starts_at_its_top(self):
        self.page.set_viewport_size({'width': 900, 'height': 400})
        long = "() => { const main = document.querySelector('main'); main.append(Object.assign(document.createElement('div'), { style: 'height: 2000px' })); }"
        self.page.evaluate("() => window.__app.navigate('goals')")
        self.page.evaluate(long)
        self.page.locator('main').evaluate('node => { node.scrollTop = 120; }')
        self.page.evaluate("() => { window.__app.ui.goalFilter = 'closed'; window.__app.render(); }")
        self.page.evaluate(long)
        self.assertEqual(self.page.locator('main').evaluate('node => node.scrollTop'), 0)

    def test_the_chat_goes_on_following_as_the_note_comes(self):
        self.follows(drawn_again=True)

    def test_and_with_nothing_drawn_again(self):
        self.follows(drawn_again=False)

    def test_and_as_a_document_slides(self):
        # It does with no call on, and no less motion asked for.
        self.context.close()
        self.open('no-preference')
        self.follows(drawn_again=True, slides=True)
        self.follows(drawn_again=False, slides=True)

    def test_and_on_a_page_that_is_behind(self):
        self.context.close()
        self.open('no-preference')
        self.page.set_viewport_size({'width': 1400, 'height': 800})
        self.page.evaluate("() => { window.__app.adapter.call.current = () => ({ kind: 'none' }); window.__app.render(); }")
        for turn in range(12):
            self.page.evaluate(SAY, f'{turn}: ' + 'words to fill a line or two of the chat ' * 8)
        for turn in range(2):
            for change in (DOCUMENT.replace('true', 'false'), '() => window.__app.dock.close()'):
                said = self.page.evaluate(BEHIND, change)
                self.assertLessEqual(said['painted'], 1, (turn, change, said))
                self.assertGreater(said['widths'], 1, 'its width never changed')
                # It still follows: what it says next is in sight.
                self.page.evaluate(SAY, f'And the answer, {turn}. ' + 'word ' * 90)
                self.assertLessEqual(self.page.evaluate(LEFT), 1, (turn, change))

    def test_a_chat_the_browser_moved_is_not_taken_for_the_owner_as_the_draft_grows(self):
        self.page.set_viewport_size({'width': 1400, 'height': 800})
        for turn in range(12):
            self.page.evaluate(SAY, f'{turn}: ' + 'words to fill a line or two of the chat ' * 8)
        for lines, up in ((6, 0), (1, 0), (6, 300)):
            self.page.locator('.chat-scroll').evaluate('(node, up) => { node.scrollTop = node.scrollHeight; node.scrollTop -= up; }', up)
            self.assertEqual(self.page.evaluate(LEFT), up)
            # There's more room, so less to scroll, and the browser puts the chat at its new end. Before the app can look, a draft takes room again.
            moved = self.page.evaluate("""lines => {
                const chat = document.querySelector('.chat-scroll'), draft = document.querySelector('#message-input'), before = chat.scrollTop;
                chat.style.marginBottom = '-60px';
                const moved = before - chat.scrollTop;
                draft.value = 'a line\\n'.repeat(lines - 1) + 'a line';
                draft.dispatchEvent(new Event('input', { bubbles: true }));
                return moved;
            }""", lines)
            self.assertEqual(moved, 0 if up else 60)
            if not up:
                self.assertLessEqual(self.page.evaluate(LEFT), 1, lines)
            self.page.locator('.chat-scroll').evaluate("node => { node.style.marginBottom = ''; }")
            self.page.locator('#message-input').fill('')
            if not up:
                self.assertLessEqual(self.page.evaluate(LEFT), 1, lines)
            self.page.evaluate(SAY, f'And another, {lines} {up}.')
            (self.assertGreater if up else self.assertLessEqual)(self.page.evaluate(LEFT), 250 if up else 1, (lines, up))

    def follows(self, drawn_again, slides=False):
        note = "kind => { window.__app.adapter.call.current = () => kind === 'none' ? { kind } : { kind, phase: 'microphone', muted: false, unsent: null }; window.__app.render(); }"
        for width in (1400, 1050):
            self.page.set_viewport_size({'width': width, 'height': 800})
            self.page.evaluate(note, 'none')
            for turn in range(12):
                self.page.evaluate(SAY, f'{turn}: ' + 'words to fill a line or two of the chat ' * 8)
            self.assertGreater(self.page.evaluate("() => { const chat = document.querySelector('.chat-scroll'); return chat.scrollHeight - chat.clientHeight; }"), 500)
            self.assertLessEqual(self.page.evaluate(LEFT), 1)
            # The note takes some of the chat's room, and a document some of its width: neither is the owner scrolling up.
            wide = None if not slides else self.page.locator('.chat-scroll').evaluate('node => node.clientWidth')
            for change in ([] if slides else [note]) + [DOCUMENT.replace('true', 'false'), '() => window.__app.dock.close()']:
                if slides:
                    self.page.evaluate(HOLD, [change, drawn_again])
                else:
                    self.page.evaluate(change, *(['on'] if change == note else []))
                    if drawn_again:
                        self.page.evaluate('() => window.__app.render()')
                # The chat is wrapped anew at once, or a little at a time.
                widths = set()
                for step in range(9 if slides else 1):
                    if not slides:
                        self.page.wait_for_timeout(50)
                    self.assertLessEqual(self.page.evaluate(SLIDE, step / 8) if slides else self.page.evaluate(LEFT), 1, (width, change))
                    widths.add(self.page.locator('.chat-scroll').evaluate('node => node.clientWidth'))
                wide = wide or max(widths)
                if slides:
                    self.assertGreater(len(widths), 6, 'nothing slid')
            self.assertEqual(self.page.locator('.chat-scroll').evaluate('node => node.clientWidth'), wide)
            self.page.evaluate(SAY, 'And the answer.')
            self.assertLessEqual(self.page.evaluate(LEFT), 1, width)
            # One who did scroll up stays there.
            self.page.locator('.chat-scroll').evaluate('node => { node.scrollTop -= 300; }')
            self.page.wait_for_timeout(50)
            self.page.evaluate(SAY, 'And another.')
            self.assertGreater(self.page.evaluate(LEFT), 250, width)
            # And one who reads just above the end isn't taken to it by the page being drawn.
            self.page.locator('.chat-scroll').evaluate('node => { node.scrollTop = node.scrollHeight - node.clientHeight - 30; }')
            self.page.wait_for_timeout(50)
            self.page.evaluate('() => window.__app.render()')
            self.page.wait_for_timeout(50)
            self.assertAlmostEqual(self.page.evaluate(LEFT), 30, delta=1)
            self.page.locator('.chat-scroll').evaluate('node => { node.scrollTop = node.scrollHeight; }')
            self.page.wait_for_timeout(50)

    def test_a_document_that_slides_leaves_the_owner_where_they_are(self):
        self.context.close()
        self.open('no-preference')
        self.page.set_viewport_size({'width': 1400, 'height': 800})
        slide, close = DOCUMENT.replace('true', 'false'), '() => window.__app.dock.close()'
        scroll = "up => { const chat = document.querySelector('.chat-scroll'); chat.scrollTop = chat.scrollHeight; chat.scrollTop -= up; }"
        for turn in range(12):
            self.page.evaluate(SAY, f'{turn}: ' + 'words to fill a line or two of the chat ' * 8)
        # At its end, however long the chat is, and drawn all the while.
        for turn in range(6):
            self.page.evaluate(SAY, f'more {turn}: ' + 'word ' * 9 * turn)
            for change in (slide, close):
                self.page.evaluate(change)
                self.page.evaluate("""async draws => {
                    for (const until = performance.now() + 400; performance.now() < until; await new Promise(requestAnimationFrame))
                        if (draws)
                            window.__app.render();
                }""", turn % 2 == 0)
                self.assertLessEqual(self.page.evaluate(LEFT), 1, (turn, change))
        # Scrolled up as it slides, they stay up.
        for by, frames in ((70, 1), (200, 4), (400, 9)):
            self.page.evaluate(scroll, 0)
            self.assertLessEqual(self.page.evaluate(LEFT), 1)
            self.page.evaluate(slide)
            self.page.evaluate("""async ([by, frames]) => {
                while (frames-- > 0)
                    await new Promise(requestAnimationFrame);
                document.querySelector('.chat-scroll').scrollTop -= by;
                for (const until = performance.now() + 400; performance.now() < until;)
                    await new Promise(requestAnimationFrame);
            }""", [by, frames])
            self.assertGreater(self.page.evaluate(LEFT), by / 2, (by, frames))
            self.page.evaluate(close)
            self.page.evaluate("""async () => { for (const until = performance.now() + 400; performance.now() < until;) await new Promise(requestAnimationFrame); }""")

    def test_the_words_being_read_stay_in_sight_at_another_width(self):
        self.context.close()
        self.open('no-preference')
        self.page.set_viewport_size({'width': 1400, 'height': 800})
        for turn in range(20):
            self.page.evaluate(SAY, ' '.join(f'n{turn}0{word}n' for word in range(400 if turn % 7 == 5 else 70)))
        slide, close = DOCUMENT.replace('true', 'false'), '() => window.__app.dock.close()'
        # What's beside the chat is put away in a narrow window, and stays so.
        for width in (900, 1400):
            self.page.set_viewport_size({'width': width, 'height': 800})
            self.page.wait_for_timeout(400)
        for up in (30, 300, 900, 2300):
            self.page.evaluate("up => { const chat = document.querySelector('.chat-scroll'); chat.scrollTop = chat.scrollHeight; chat.scrollTop -= up; }", up)
            self.page.evaluate(LEFT)
            word = self.page.evaluate(WORD, None)
            place = self.page.evaluate(WORD, word)
            # In the line at the top, or the next, where that line is broken elsewhere.
            for width in (900, 390, 700):
                self.page.set_viewport_size({'width': width, 'height': 800})
                self.page.wait_for_timeout(400)
                self.assertAlmostEqual(self.page.evaluate(WORD, word), place, delta=30, msg=str((up, width)))
            self.page.set_viewport_size({'width': 1400, 'height': 800})
            self.page.wait_for_timeout(400)
            self.assertAlmostEqual(self.page.evaluate(WORD, word), place, delta=1, msg=str(up))
            for change, delta in ((slide, 30), (close, 1)):
                self.page.evaluate(change)
                self.page.wait_for_timeout(450)
                self.page.evaluate('() => window.__app.render()')
                self.assertAlmostEqual(self.page.evaluate(WORD, word), place, delta=delta, msg=str((up, change)))
        # Scrolled in the frame its width changes in, a longer chat goes on from those words.
        for turn in range(20, 60):
            self.page.evaluate(SAY, ' '.join(f'n{turn}0{word}n' for word in range(70)))
        for by in (20, -20):
            self.page.evaluate("() => { const chat = document.querySelector('.chat-scroll'); chat.scrollTop = chat.scrollHeight * .8; }")
            self.page.evaluate(LEFT)
            word = self.page.evaluate(WORD, None)
            place = self.page.evaluate(WORD, word)
            self.page.evaluate("""by => {
                const chat = document.querySelector('.chat-scroll');
                chat.style.maxWidth = '420px';
                chat.scrollTop += by;
            }""", by)
            self.page.evaluate(LEFT)
            self.assertAlmostEqual(self.page.evaluate(WORD, word), place - by, delta=30, msg=str(by))
            self.page.evaluate("() => { document.querySelector('.chat-scroll').style.maxWidth = ''; }")
            self.page.evaluate(LEFT)
        self.page.evaluate("() => { document.querySelector('.chat-scroll').scrollTop = 0; }")
        self.page.evaluate(LEFT)
        for width in (390, 1400):
            self.page.set_viewport_size({'width': width, 'height': 800})
            self.page.wait_for_timeout(400)
            self.assertEqual(self.page.evaluate("() => document.querySelector('.chat-scroll').scrollTop"), 0)

    def test_a_taller_box_moves_nobody_and_new_words_take_along_who_is_near(self):
        # A phone's: there the note takes some of the chat's height.
        self.page.set_viewport_size({'width': 390, 'height': 900})
        for turn in range(12):
            self.page.evaluate(SAY, f'{turn}: ' + 'words to fill a line or two of the chat ' * 8)
        place = "() => document.querySelector('.chat-scroll').scrollTop"
        box = "height => { document.querySelector('#message-input').style.minHeight = height; }"
        self.told(kind='none')
        self.page.evaluate("() => { const chat = document.querySelector('.chat-scroll'); chat.scrollTop = chat.scrollHeight; chat.scrollTop -= 30; }")
        self.assertEqual(self.page.evaluate(LEFT), 30)
        top = self.page.evaluate(place)
        self.told(kind='on')
        self.assertGreater(self.page.evaluate(LEFT), 40)
        self.assertEqual(self.page.evaluate(place), top)
        self.told(kind='none')
        self.assertEqual(self.page.evaluate(LEFT), 30)
        self.page.evaluate(box, '140px')
        self.assertGreater(self.page.evaluate(LEFT), 60)
        self.assertEqual(self.page.evaluate(place), top)
        self.page.evaluate(box, '')
        self.assertEqual(self.page.evaluate(LEFT), 30)
        self.page.evaluate(SAY, 'New words, near the end.')
        self.assertLessEqual(self.page.evaluate(LEFT), 1)
        # Who was near it still is when less of the chat is in sight: only its size changed.
        self.page.evaluate("() => { document.querySelector('.chat-scroll').scrollTop -= 30; }")
        self.assertEqual(self.page.evaluate(LEFT), 30)
        self.page.evaluate(box, '140px')
        self.assertGreater(self.page.evaluate(LEFT), 60)
        self.page.evaluate(SAY, 'And more, with less in sight.')
        self.assertLessEqual(self.page.evaluate(LEFT), 1)
        self.page.evaluate(box, '')
        # At its end it's kept there, and at the very top too.
        self.page.evaluate(box, '140px')
        self.assertLessEqual(self.page.evaluate(LEFT), 1)
        self.page.evaluate("() => { document.querySelector('.chat-scroll').scrollTop = 0; window.__app.render(); }")
        self.page.evaluate(LEFT)
        self.assertEqual(self.page.evaluate(place), 0)

    def test_only_the_owner_moves_the_chat(self):
        self.context.close()
        self.open('no-preference')
        self.page.set_viewport_size({'width': 1400, 'height': 800})
        for turn in range(12):
            self.page.evaluate(SAY, f'{turn}: ' + 'words to fill a line or two of the chat ' * 8)
        up = "up => { const chat = document.querySelector('.chat-scroll'); chat.scrollTop = chat.scrollHeight; chat.scrollTop -= up; }"
        box, jump = self.page.locator('#message-input'), self.page.locator('.jump-to-latest')
        # A message of several lines, typed at the chat's end, and one put in at once.
        self.page.evaluate(up, 0)
        box.click()
        low = box.bounding_box()['height']
        for _ in range(5):
            self.page.keyboard.type('a line')
            self.page.keyboard.press('Shift+Enter')
            self.assertLessEqual(self.page.evaluate(LEFT), 1)
        self.assertGreater(box.bounding_box()['height'], low + 60)
        box.fill('')
        box.fill('a line\n' * 9)
        self.assertLessEqual(self.page.evaluate(LEFT), 1)
        # With that draft in it, the page is drawn anew.
        for by in (30, 80, 300):
            self.page.evaluate(up, by)
            self.assertEqual(self.page.evaluate(LEFT), by)
            expect(jump).to_be_visible(visible=by >= 60)
            self.page.evaluate('() => window.__app.render()')
            self.assertEqual(self.page.evaluate(LEFT), by)
        box.fill('')
        # A document is opened and closed.
        for by in (30, 300):
            self.page.evaluate(up, by)
            self.assertEqual(self.page.evaluate(LEFT), by)
            for change in (DOCUMENT.replace('true', 'false'), '() => window.__app.dock.close()'):
                self.page.evaluate(change)
                self.page.wait_for_timeout(500)
            self.assertEqual(self.page.evaluate(LEFT), by)
        # Left higher up, and shown its end while the chat list is away: new words take them along, as many as come.
        # How far up that is depends on the font.
        for by in range(200, 60, -20):
            self.page.evaluate(up, by)
            self.assertEqual(self.page.evaluate(LEFT), by)
            self.page.evaluate('() => { window.__app.ui.navOpen = false; window.__app.render(); }')
            if self.page.evaluate(LEFT) <= 1:
                break
            self.page.evaluate('() => { window.__app.ui.navOpen = true; window.__app.render(); }')
            self.page.evaluate(LEFT)
        self.assertLessEqual(self.page.evaluate(LEFT), 1)
        for turn in range(4):
            self.page.evaluate(SAY, f'{turn} beside: ' + 'words, and more than the place they were left at is up ' * 30)
            self.assertLessEqual(self.page.evaluate(LEFT), 1)
        self.page.evaluate('() => { window.__app.ui.navOpen = true; window.__app.render(); }')
        # Near its end, and new words come while a call's note takes some of the room, as it does on a phone.
        self.page.set_viewport_size({'width': 390, 'height': 900})
        self.told(kind='none')
        self.page.evaluate(up, 30)
        self.assertEqual(self.page.evaluate(LEFT), 30)
        self.told(kind='on')
        self.assertGreater(self.page.evaluate(LEFT), 60)
        self.page.evaluate('() => window.__app.render()')
        self.page.evaluate(LEFT)
        self.page.evaluate(SAY, 'New words, beside the note.')
        self.assertLessEqual(self.page.evaluate(LEFT), 1)
        self.told(kind='none')
        self.page.set_viewport_size({'width': 1400, 'height': 800})
        # The window is made lower.
        self.page.evaluate(up, 30)
        self.assertEqual(self.page.evaluate(LEFT), 30)
        self.page.set_viewport_size({'width': 1400, 'height': 700})
        self.assertEqual(self.page.evaluate(LEFT), 130)
        self.page.set_viewport_size({'width': 1400, 'height': 800})
        self.assertEqual(self.page.evaluate(LEFT), 30)
        # On its way to its end, the page is drawn anew.
        self.page.evaluate(up, 1200)
        jump.click()
        self.page.evaluate("""async () => {
            for (let turn = 0; turn < 10; turn++) {
                await new Promise(done => setTimeout(done, 50));
                window.__app.render();
            }
        }""")
        self.assertLessEqual(self.page.evaluate(LEFT), 1)

    def test_the_note_covers_nothing(self):
        for width in (1400, 390):
            self.page.set_viewport_size({'width': width, 'height': 800})
            self.told(unsent='some words that were heard and not sent, long enough to take a few lines')
            self.page.evaluate(DOCUMENT)
            last = self.page.locator('#last')
            last.evaluate("node => { window.__pressed = 0; node.addEventListener('click', () => window.__pressed++); const body = node.closest('.dock-body'); body.scrollTop = body.scrollHeight; }")
            note, control = self.page.locator('.call-note').bounding_box(), last.bounding_box()
            self.assertLessEqual(control['y'] + control['height'], note['y'])
            self.page.evaluate('() => window.__app.dock.close()')
            self.assertEqual(self.page.evaluate("() => document.documentElement.style.getPropertyValue('--call-room')"), '0px')

    def test_escape_stops_the_answer_before_anything_closes(self):
        self.page.evaluate(DOCUMENT)
        self.page.locator('#last').evaluate("node => { node.before(Object.assign(document.createElement('input'), { type: 'checkbox', id: 'tick', checked: true }), Object.assign(document.createElement('input'), { id: 'typed', value: 'words' }), Object.assign(document.createElement('input'), { type: 'search', id: 'sought', value: 'words' })); }")
        self.told(phase='speaking')
        for field in ('#tick', '#typed', '#sought'):
            self.page.locator(field).focus()
            self.page.keyboard.press('Escape')
            self.assertEqual(self.asked(), ['hush'], field)
            self.assertTrue(self.page.evaluate('() => window.__app.dock.isOpen'), field)
        self.told(phase='listening')
        self.page.locator('#tick').focus()
        self.page.keyboard.press('Escape')
        self.assertEqual(self.asked(), [])
        self.assertFalse(self.page.evaluate('() => window.__app.dock.isOpen'))

    def test_the_keyboard_goes_round_the_document_and_the_note(self):
        self.page.evaluate(DOCUMENT)
        self.page.locator('#last').focus()
        self.page.keyboard.press('Tab')
        self.assertEqual(self.focused(), 'call-mute')
        self.page.keyboard.press('Tab')
        self.assertEqual(self.focused(), 'call-end')
        self.page.keyboard.press('Tab')
        self.assertTrue(self.page.evaluate("() => document.activeElement.closest('.dock-header') !== null"))
        self.page.keyboard.press('Shift+Tab')
        self.assertEqual(self.focused(), 'call-end')

    def test_the_keyboard_is_never_dropped(self):
        kept = DOCUMENT.replace('expanded: true', 'expanded: true, preserveRail: true')
        beside = kept.replace('expanded: true', 'expanded: false')
        for width, covered, end in ((1400, None, 'main'), (1400, DOCUMENT, 'artifact-dock-title'), (1400, kept, 'artifact-dock-title'), (900, beside, 'artifact-dock-title')):
            self.page.set_viewport_size({'width': width, 'height': 800})
            self.told(kind='on', phase='listening', muted=False, unsent=None)
            if covered:
                self.page.evaluate(covered)
            self.page.locator('#call-end').focus()
            self.page.keyboard.press('Enter')
            self.assertEqual(self.focused(), 'call-note')
            self.page.locator('#call-dismiss').focus()
            self.page.keyboard.press('Enter')
            self.assertEqual(self.focused(), end)
            self.assertEqual(self.asked(), ['end', 'dismiss'])

if __name__ == '__main__':
    unittest.main(verbosity=2)
