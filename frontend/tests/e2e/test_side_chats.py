"""The owner's side chats (WO-078), in a real browser: the live app over a stand-in for its
connection to Hatchling, in the page. What's asked of it is kept in `window.__broker`, which also
says what Hatchling does."""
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
# Keeps side chats, as many as three, and takes messages. A run is on until the test ends it.
BROKER = """(() => {
    const welcome = WELCOME_HERE, asked = [], chats = CHATS_HERE;
    let socket, isAway = false, seq = 0, opened = 0, list = 'read', clock = 1790000000000, model = null, choice = null, isSilent = false, isStuck = false, isSlow = false, held = null, heard = null, lost = null;
    const say = frame => socket?.dispatchEvent(new MessageEvent('message', { data: JSON.stringify(frame) }));
    const tell = body => say({ type: 'event', seq: ++seq, ts: new Date(clock + seq * 1000).toISOString(), body });
    const chat = (chat_id, message_id, author, text, more = {}) => tell({ kind: 'chat_message', chat_id, message_id, author, text, ...more });
    const status = (state, chat_id, waits_for) => tell({ kind: 'agent_status', state, detail: '', ...(chat_id === 'local' ? {} : { chat_id }), ...(waits_for ? { waits_for } : {}) });
    const refused = (reason, said) => ({ result: 'refused', reason, said });
    // Takes the chat out of what every other uses: which did.
    const leaves = id => {
        const left = chats.filter(one => one.uses?.includes(id));
        left.forEach(one => { chats[chats.indexOf(one)] = { ...one, uses: one.uses.filter(word => word !== id) }; });
        return left.map(one => one.chat_id);
    };
    const shares = (at, { chat_id, memory, uses = [] }) => {
        for (const pick of uses.filter(word => word !== 'shared' && word !== 'local').map(word => chats.find(one => one.chat_id === word && word !== chat_id))) {
            if (pick === undefined)
                return refused('no_such_pick', 'A chat you picked isn’t there any more, or it’s this one. Pick again.');
            if (pick.uses?.length > 0)
                return refused('pick_uses_others', `“${pick.title}” uses other chats itself, so no chat can use it. Take those away there first.`);
        }
        const by = chats.find(one => one.uses?.includes(chat_id));
        if (by !== undefined && uses.length > 0 && chats[at].memory === 'separate')
            return refused('is_picked', `“${by.title}” uses this chat, so this one can’t use others. Take it away there first.`);
        const left = chats[at].memory === 'shared' && memory === 'separate' ? leaves(chat_id) : [];
        const { uses: before, ...chat } = chats[at];
        chats[at] = { ...chat, memory, ...(uses.length > 0 ? { uses, used_others: true } : {}) };
        return { result: 'memory_set', chat: chats[at], ...(left.length > 0 ? { left } : {}) };
    };
    const manage = op => {
        const at = chats.findIndex(one => one.chat_id === op.chat_id);
        if (op.op === 'list')
            return list === 'read' ? { result: 'listed', chats: chats.map(one => ({ schedules: [], ...one })) } : refused(list, 'Your side chats can’t be read. Hatchling’s log says why.');
        if (op.op === 'open') {
            if (chats.length === 3)
                return refused('full', 'You have as many side chats as there can be. Delete one to open another.');
            chats.push({ chat_id: `chat-${++opened}`, title: op.title, opened_at: 1790000000 + opened, memory: op.memory });
            setTimeout(() => tell({ kind: 'chats_changed' }));
            return { result: 'opened', chat: chats.at(-1) };
        }
        if (at === -1)
            return refused('unknown', 'That chat isn’t there any more.');
        setTimeout(() => tell({ kind: 'chats_changed' }));
        if (op.op === 'rename') {
            chats[at] = { ...chats[at], title: op.title };
            return { result: 'renamed', chat: chats[at] };
        }
        if (op.op === 'set_memory' && isStuck)
            return refused('failed', 'That couldn’t be kept, so nothing changed.');
        if (op.op === 'set_memory')
            return shares(at, op);
        chats.splice(at, 1);
        leaves(op.chat_id);
        return { result: 'deleted', chat_id: op.chat_id };
    };
    // What each chat keeps for itself: the first it has are of one.
    const own = { 'chat-1': [['chat-1/a', 'The surprise is on Friday.'], ['chat-1/b', 'It’s for Ines.']] };
    const keeps = op => {
        const kept = own[op.chat_id] ?? [];
        if (op.op === 'list')
            return { result: 'listed', kept: kept.map(([id, content]) => ({ id, content, kept_at: 1790000000, approved: false, kept_by: 'automatic', from: { from: 'chat', chat: op.chat_id } })), ...(op.chat_id ? {} : { in_chats: Object.keys(own).filter(id => own[id].length > 0) }) };
        if (op.op === 'recently_forgotten') {
            // The last a chat's list asks: it has all of it once this answer is there.
            setTimeout(() => setTimeout(() => heard?.()));
            return { result: 'recently_forgotten', forgotten: [] };
        }
        if (op.op !== 'forget')
            return { result: 'off' };
        if (isStuck)
            return { result: 'failed' };
        asked.push(['forget', op.id, '']);
        const [of] = op.id.split('/');
        own[of] = (own[of] ?? []).filter(([id]) => id !== op.id);
        return { result: 'forgotten' };
    };
    const answer = (action, id) => {
        switch (action.action) {
            case 'read_model': return model === null ? { result: 'refused', reason: 'unavailable' } : { result: 'model', model };
            case 'set_model':
                choice = { id, name: action.name };
                return null;
            case 'manage_memory':
                if (held && action.op.op === 'list') {
                    held.push({ type: 'action_result', request_id: id, result: { result: 'memory', outcome: keeps(action.op) } });
                    return null;
                }
                return { result: 'memory', outcome: keeps(action.op) };
            case 'manage_chats':
                if (action.op.op !== 'list')
                    asked.push([action.op.op, action.op.chat_id ?? '', action.op.title ?? action.op.memory ?? (action.op.cancel ?? []).join(' '), ...(action.op.uses ?? [])]);
                else if (isSlow)
                    return null;
                if (action.op.op === 'set_memory' && lost !== null) {
                    if (lost)
                        manage(action.op);
                    lost = null;
                    window.__broker.away(true);
                    return null;
                }
                return { result: 'chats', outcome: manage(action.op) };
            case 'send_message': {
                if (isSilent)
                    return null;
                if (action.memory === 'separate' && chats.find(one => one.chat_id === action.chat_id)?.memory === 'shared') {
                    asked.push(['refused', action.chat_id, action.text]);
                    return { result: 'refused', reason: 'chat_shares' };
                }
                const id = `msg-${asked.push(['send', action.chat_id, action.text])}`;
                chat(action.chat_id, id, 'user', action.text);
                return { result: 'message_accepted', message_id: id };
            }
            case 'stop_run':
                asked.push(['stop', action.chat_id, '']);
                setTimeout(() => status('idle', action.chat_id));
                return { result: 'run_stopped', chat_id: action.chat_id };
            case 'decide':
                asked.push(['decide', action.confirmation_id, action.decision]);
                setTimeout(() => tell({ kind: 'confirmation_decided', confirmation_id: action.confirmation_id, decision: action.decision, revision: 1 }));
                return { result: 'decided', confirmation_id: action.confirmation_id, decision: action.decision };
            default: return { result: 'refused', reason: 'unavailable' };
        }
    };
    window.__broker = {
        asked, chats, chat, status, tell,
        list: now => { list = now; },
        // It has two models to choose from, which the app reads as its window comes back into view. A choice waits till it's said whether it's taken.
        models: () => {
            model = { endpoint: 'http://127.0.0.1:11434/v1', configured: 'gemma4:12b', available: ['gemma4:12b', 'qwen3.5:9b'], server: 'first', servers: [] };
            window.dispatchEvent(new Event('focus'));
        },
        chosen: isTaken => {
            model = isTaken ? { ...model, chosen: choice.name } : model;
            say({ type: 'action_result', request_id: choice.id, result: isTaken ? { result: 'model', model } : { result: 'refused', reason: 'unavailable' } });
        },
        choosing: () => choice !== null,
        // The network goes, and with it the connection: none opens until it's back.
        away: now => {
            isAway = now;
            if (now)
                socket.dispatchEvent(new Event('close'));
        },
        // The connection goes as the next change of what a chat shares gets there, and it's done or it isn't.
        loses: isDone => { lost = isDone; },
        // It answers no message from here on: whether one arrived isn't known.
        silent: () => { isSilent = true; },
        // It doesn't say any more which chats there are.
        slow: () => { isSlow = true; },
        // Nothing can be written there, or it can again.
        stuck: now => { isStuck = now; },
        // What's asked of what's kept is answered only once it's let go.
        holds: () => { held = []; },
        letGo: () => new Promise(done => {
            heard = done;
            held.splice(0).forEach(say);
            held = null;
        }),
        // Hours go by at Hatchling.
        later: hours => { clock += hours * 3600000; },
        // What another device did.
        elsewhere: change => { change(chats); tell({ kind: 'chats_changed' }); },
        // What a block does: the request for the site itself is decided no, and one that only names the site is taken back.
        blocked: (own, named) => {
            tell({ kind: 'confirmation_decided', confirmation_id: own, decision: 'deny', revision: 1 });
            tell({ kind: 'confirmation_closed', confirmation_id: named, reason: 'withdrawn', revision: 1 });
        },
        // What a run waits `minutes` for, or nothing does.
        ask: (confirmation_id, chat_id, minutes = 1440) => tell({ kind: 'confirmation', confirmation_id, revision: 1, chat_id, summary: 'Let the agent read a site', expires_at: new Date(clock + (seq + 1) * 1000 + minutes * 60000).toISOString(), digest: 'd'.repeat(64), grant_key: 'web.visit:https://a.example', scopes: ['once'], fields: [{ label: 'Site', value: 'https://a.example', source: 'broker' }] }),
    };
    window.WebSocket = class extends EventTarget {
        constructor() {
            super();
            socket = this;
            setTimeout(() => this.dispatchEvent(new Event(isAway ? 'close' : 'open')));
        }
        send(text) {
            const frame = JSON.parse(text);
            setTimeout(() => {
                if (frame.type === 'hello')
                    say(welcome);
                else if (frame.type === 'action') {
                    const result = answer(frame.action, frame.request_id);
                    if (result !== null)
                        say({ type: 'action_result', request_id: frame.request_id, result });
                }
            });
        }
        close() { }
    };
})()"""
# What of an open dialog goes past its sides, of what's shown.
WIDE = """() => [...document.querySelectorAll('dialog, dialog *')].filter(one => {
    const { left, right } = one.getBoundingClientRect(), own = one.closest('dialog').getBoundingClientRect();
    return one.checkVisibility() && (right > innerWidth + 1 || right > own.right + 1 || left < own.left - 1);
}).map(one => `${one.tagName} ${one.className}`)"""
TAXES, GARDEN = {'chat_id': 'chat-taxes', 'title': 'Taxes', 'opened_at': 1790000000, 'memory': 'shared'}, {'chat_id': 'chat-garden', 'title': 'Garden', 'opened_at': 1789000000, 'memory': 'shared'}
# Kept separate (WO-082): one, one that used others before, and one that does (#1494).
APART, TRIP = {**TAXES, 'chat_id': 'chat-1', 'memory': 'separate'}, {**TAXES, 'chat_id': 'chat-trip', 'title': 'Trip', 'memory': 'separate', 'used_others': True}
WORK = {**TRIP, 'chat_id': 'chat-work', 'title': 'Work', 'uses': ['shared']}


class Files(SimpleHTTPRequestHandler):
    """The built app, by a server of its own on this computer."""
    extensions_map = {**SimpleHTTPRequestHandler.extensions_map, '.js': 'text/javascript'}
    protocol_version = 'HTTP/1.1'

    def do_GET(self):
        if self.path != '/empty':
            super().do_GET()
            return
        empty = b'<!doctype html><title>Empty</title>'
        self.send_response(200)
        self.send_header('Content-Type', 'text/html')
        self.send_header('Content-Length', str(len(empty)))
        self.end_headers()
        self.wfile.write(empty)

    def log_message(self, *_):
        pass


class Server(ThreadingHTTPServer):
    # The app asks for more than 200 modules at once: with the usual room for five, a busy computer turns some away, and it never starts.
    request_queue_size = 128


class SideChatTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = Server(('127.0.0.1', 0), partial(Files, directory=str(DIST)))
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

    def open(self, *chats, width=1280, height=844, first=''):
        self.context = self.browser.new_context(viewport={'width': width, 'height': height}, reduced_motion='reduce')
        self.addCleanup(self.context.close)
        self.page = self.context.new_page()
        self.page.set_default_timeout(6000)
        self.errors = []
        self.addCleanup(lambda: self.assertEqual(self.errors, []))
        self.page.on('pageerror', lambda e: self.errors.append(str(e)))
        self.page.goto(f'{self.site}/empty')
        self.page.add_init_script(BROKER.replace('WELCOME_HERE', json.dumps(self.page.evaluate(WELCOME))).replace('CHATS_HERE', json.dumps(chats)) + ';' + first)
        self.page.goto(f'{self.site}/index.html#hatchling-ui={TOKEN}')
        self.box = self.page.locator('#message-input')
        self.words = self.page.locator('.chat-scroll')
        self.dialog = self.page.get_by_role('dialog')
        self.names = self.page.locator('.chat-nav-title')
        if not first and width > 800:
            expect(self.names).to_have_count(len(chats))

    def go(self, name):
        # How many messages wait to be sent is in its button's name too, so it isn't found by that alone.
        (self.page.locator('.main-chat-link') if name == 'Main chat' else self.names.filter(has_text=name)).first.click()

    def row(self, name):
        return self.page.locator('.chat-nav-row').filter(has_text=name)

    def broker(self, does):
        self.page.evaluate(f'() => {{ const broker = window.__broker; {does} }}')

    def asked(self):
        return self.page.evaluate('() => window.__broker.asked')

    def send(self, words):
        self.box.fill(words)
        self.box.press('Enter')
        expect(self.words).to_contain_text(words)

    def settle(self):
        # A press counts once what it's on has stood there for half a second.
        self.page.evaluate("() => { window.__from = performance.now(); }")
        self.page.wait_for_function('() => performance.now() - window.__from > 550')

    def manage(self, name, does):
        self.row(name).locator('summary').click()
        # In the menu: the page's own way to Memory is a button of that name too.
        opened = self.page.locator('.menu-popover')
        opened.get_by_role('button', name=does).or_(opened.get_by_role('menuitem', name=does)).locator('visible=true').click()

    def choice(self, what):
        return self.dialog.locator(f'input[name=memory][value={what}]')

    def pick(self, name):
        return self.dialog.get_by_role('checkbox', name=name)

    def test_one_is_opened_named_and_deleted_and_says_what_goes(self):
        self.open()
        expect(self.page.locator('.sidebar-empty')).to_have_text('Start a side chat to keep a topic separate.')
        self.page.get_by_role('button', name='New side chat').click()
        # Ready to be named: typed at once, the name goes where it's asked for.
        expect(self.dialog.get_by_role('textbox')).to_be_focused()
        self.dialog.get_by_role('textbox').fill('Taxes')
        # Pressed twice, it's one.
        self.dialog.get_by_role('button', name='Create side chat').dblclick()
        expect(self.dialog).to_have_count(0)
        expect(self.names).to_have_text(['Taxes'])
        expect(self.box).to_be_focused()
        expect(self.words).to_contain_text('A conversation of its own')
        expect(self.words).to_contain_text('What you tell it about yourself here may be remembered at once.')
        self.assertTrue(self.page.url.endswith('#chat/chat-1'))
        self.send('What’s due?')
        self.manage('Taxes', 'Rename chat')
        expect(self.dialog.get_by_role('textbox')).to_be_focused()
        self.dialog.get_by_role('textbox').fill('Taxes 2026')
        self.dialog.get_by_role('button', name='Save name').click()
        expect(self.names).to_have_text(['Taxes 2026'])
        expect(self.row('Taxes 2026').locator('summary')).to_be_focused()
        expect(self.words).to_contain_text('What’s due?')
        self.box.fill('Not yet')
        self.manage('Taxes 2026', 'Delete chat')
        expect(self.dialog).to_contain_text('Delete “Taxes 2026”?')
        expect(self.dialog).to_contain_text('everything said in it, on all your devices, and what you’ve written and not sent.')
        expect(self.dialog).to_contain_text('what Hatchling remembers for all your chats, also what it learned here while this chat shared, the schedules you asked for, and files Hatchling made')
        self.assertEqual(len(self.asked()), 3, 'nothing goes before the owner says so')
        self.dialog.get_by_role('button', name='Delete chat').click()
        expect(self.names).to_have_count(0)
        expect(self.words).not_to_contain_text('What’s due?')
        expect(self.box).to_have_value('')
        expect(self.page.locator('.main-chat-link')).to_be_focused()
        self.assertTrue(self.page.evaluate("() => window.dispatchEvent(new Event('beforeunload', { cancelable: true }))"), 'nothing of it is left that leaving would lose')
        self.assertTrue(self.page.url.endswith('#chat/main'))
        self.assertEqual(self.asked(), [['open', '', 'Taxes'], ['send', 'chat-1', 'What’s due?'], ['rename', 'chat-1', 'Taxes 2026'], ['delete', 'chat-1', '']])

    def test_one_is_opened_separate_and_says_so_everywhere(self):
        self.open()
        self.page.get_by_role('button', name='New side chat').click()
        self.dialog.get_by_role('textbox').fill('Surprise')
        shared, separate = (self.dialog.get_by_role('radio', name=name) for name in ('Shared', 'Separate'))
        expect(shared).to_be_checked()
        expect(self.dialog).to_contain_text('Knows nothing from outside this chat. What you write and what it remembers stay here. Schedules and follow-ups you ask for here answer here, without this chat’s memory.')
        expect(self.dialog).to_contain_text('This keeps memory apart, not files or the sites you’re signed in to. All chats use the same computer and browser')
        # By the keyboard alone, from the name.
        self.page.keyboard.press('Tab')
        expect(shared).to_be_focused()
        self.page.keyboard.press('ArrowDown')
        expect(separate).to_be_checked()
        self.page.keyboard.press('Enter')
        expect(self.dialog).to_have_count(0)
        self.assertEqual(self.page.evaluate('() => window.__broker.chats[0].memory'), 'separate')
        expect(self.words).to_contain_text('Kept to itself')
        expect(self.row('Surprise').locator('.chat-separate')).to_have_text('Separate')
        # Beside its name, the way to change it.
        self.page.get_by_role('button', name='Separate: memory in “Surprise”').click()
        expect(self.dialog.get_by_role('heading', name='Memory in “Surprise”')).to_be_visible()
        self.page.keyboard.press('Escape')
        self.manage('Surprise', 'Delete chat')
        expect(self.dialog).to_contain_text('what was kept for this chat alone goes too')

    def test_what_it_shares_is_changed_later_and_what_it_keeps_is_forgotten_there(self):
        for width, height in ((1280, 844), (320, 640)):
            with self.subTest(width=width):
                self.open({**TAXES, 'chat_id': 'chat-1', 'memory': 'separate'}, width=width, height=height)
                self.broker("broker.status('working', 'chat-1');")
                if width < 800:
                    self.page.locator('#chat-navigation-toggle').click()
                self.manage('Taxes', 'Memory')
                change = self.dialog.get_by_role('button', name='Change')
                expect(change).to_be_disabled()
                expect(self.dialog.locator('.chat-memory-entry')).to_have_count(2)
                self.dialog.get_by_role('radio', name='Shared').check()
                expect(self.dialog).to_contain_text('The agent starts afresh here: what was said above stays for you to read, and isn’t given to it any more.')
                expect(self.dialog).to_contain_text('Hatchling is working in this chat. Changing this stops it.')
                self.assertEqual(self.page.evaluate(WIDE), [], 'all of it is in sight, side to side')
                self.dialog.get_by_role('button', name='Forget: The surprise is on Friday.').click()
                asks = self.dialog.filter(has_text='can’t be undone')
                expect(asks).to_contain_text('deleted for good, in every chat')
                self.assertEqual(self.asked(), [])
                asks.get_by_role('button', name='Forget', exact=True).click()
                left = self.dialog.locator('.chat-memory-entry')
                expect(left).to_have_count(1)
                expect(left).to_contain_text('It’s for Ines.')
                expect(self.dialog.get_by_role('heading', name='Kept in this chat')).to_be_focused()
                change.click()
                expect(self.dialog.get_by_role('status').filter(has_text='This chat is shared now, and the agent starts afresh in it.')).to_be_visible()
                expect(self.dialog).to_contain_text('Not used while this chat is shared.')
                expect(change).to_be_disabled()
                expect(self.dialog.get_by_role('radio', name='Shared')).to_be_focused()
                expect(self.page.locator('.toast')).to_have_count(0)
                self.assertEqual(self.asked(), [['forget', 'chat-1/a', ''], ['set_memory', 'chat-1', 'shared']])
                self.page.keyboard.press('Escape')
                expect(self.row('Taxes').locator('.chat-separate')).to_have_count(0)

    def test_what_cant_be_changed_there_is_said_there_and_the_choice_is_what_holds(self):
        self.open({**TAXES, 'chat_id': 'chat-1', 'memory': 'separate'})
        self.manage('Taxes', 'Memory')
        shared, separate = self.choice('shared'), self.choice('separate')
        change, says = self.dialog.get_by_role('button', name='Change'), self.dialog.get_by_role('alert')
        self.broker('broker.stuck(true);')
        shared.check()
        change.click()
        expect(says).to_have_text('That couldn’t be kept, so nothing changed.')
        expect(separate).to_be_checked()
        expect(separate).to_be_focused()
        expect(change).to_be_disabled()
        expect(self.dialog).not_to_contain_text('The agent starts afresh here')
        forget = self.dialog.get_by_role('button', name='Forget: The surprise is on Friday.')
        forget.click()
        self.dialog.get_by_role('button', name='Forget', exact=True).click()
        expect(says).not_to_contain_text('nothing changed')
        expect(says).to_contain_text('couldn’t')
        expect(self.dialog.locator('.chat-memory-entry')).to_have_count(2)
        expect(self.dialog.get_by_role('heading', name='Kept in this chat')).to_be_focused()
        expect(self.page.locator('.toast')).to_have_count(0)
        # What's said last is all that's said.
        self.broker('broker.stuck(false);')
        shared.check()
        change.click()
        expect(self.dialog.get_by_role('status').filter(has_text='This chat is shared now')).to_be_visible()
        expect(self.dialog).not_to_contain_text('couldn’t')

    def test_the_memory_dialog_follows_what_happens_while_it_is_open(self):
        self.open({**TAXES, 'chat_id': 'chat-1', 'memory': 'shared'})
        self.manage('Taxes', 'Memory')
        shared, separate = self.choice('shared'), self.choice('separate')
        change = self.dialog.get_by_role('button', name='Change')
        expect(self.dialog).to_contain_text('Not used while this chat is shared.')
        separate.check()
        expect(self.dialog).to_contain_text('From your next message')
        expect(self.dialog).not_to_contain_text('Changing this stops it.')
        # A run starts only now.
        self.broker("broker.status('working', 'chat-1');")
        expect(self.dialog).to_contain_text('Hatchling is working in this chat. Changing this stops it.')
        self.broker("broker.status('idle', 'chat-1');")
        expect(self.dialog).not_to_contain_text('Changing this stops it.')
        # Another window sets it, to what's chosen here, and back.
        self.broker("broker.elsewhere(chats => { chats[0] = { ...chats[0], memory: 'separate' }; });")
        expect(self.dialog.get_by_role('status').filter(has_text='This chat is separate now.')).to_be_visible()
        expect(self.dialog).not_to_contain_text('Not used while this chat is shared.')
        expect(change).to_be_disabled()
        expect(separate).to_be_checked()
        self.broker("broker.elsewhere(chats => { chats[0] = { ...chats[0], memory: 'shared' }; });")
        expect(shared).to_be_checked()
        expect(change).to_be_disabled()
        expect(self.dialog).to_contain_text('Not used while this chat is shared.')
        # A press as what's kept is drawn anew isn't lost.
        self.broker('broker.holds();')
        self.broker("broker.elsewhere(chats => { chats[0] = { ...chats[0], memory: 'separate' }; });")
        expect(separate).to_be_checked()
        self.dialog.get_by_role('button', name='Forget: The surprise is on Friday.').hover()
        self.page.mouse.down()
        self.broker('return broker.letGo();')
        self.page.mouse.up()
        forgets = self.page.locator('dialog[open]').last
        expect(forgets).to_contain_text('The surprise is on Friday.')
        forgets.get_by_role('button', name='Cancel').click()
        expect(self.dialog).not_to_contain_text('Not used while this chat is shared.')
        # Deleted there, there's nothing of it to choose.
        self.broker('broker.elsewhere(chats => { chats.pop(); });')
        expect(self.dialog).to_have_count(0)
        self.assertEqual(self.asked(), [])

    def test_a_separate_chat_is_let_use_others_and_says_so_wherever_it_is_named(self):
        for width, height in ((1280, 844), (320, 640)):
            with self.subTest(width=width):
                self.open(APART, GARDEN, TRIP, WORK, width=width, height=height)
                if width < 800:
                    self.page.locator('#chat-navigation-toggle').click()
                self.manage('Taxes', 'Memory')
                change, picks = self.dialog.get_by_role('button', name='Change'), self.dialog.get_by_role('group', name='This chat may use', exact=True)
                expect(picks).to_have_count(0)
                # By the keyboard alone, from the choice into the list.
                self.choice('separate').focus()
                self.page.keyboard.press('ArrowDown')
                expect(self.choice('uses')).to_be_checked()
                expect(picks).to_be_visible()
                expect(self.dialog).to_contain_text('Nothing is ticked, so this is the same as Separate.')
                expect(change).to_be_disabled()
                self.page.keyboard.press('Tab')
                expect(self.pick('What your shared chats remember')).to_be_focused()
                self.page.keyboard.press('Tab')
                expect(self.pick('Main chat')).to_be_focused()
                self.page.keyboard.press('Tab')
                expect(self.pick('Garden')).to_be_focused()
                self.page.keyboard.press('Space')
                expect(self.pick('Garden')).to_be_checked()
                # One that uses others itself stands there, passed over, with why.
                expect(self.pick('Work')).to_be_disabled()
                expect(picks).to_contain_text('Can’t be ticked, as it uses other chats itself.')
                self.page.keyboard.press('Tab')
                expect(self.pick('Trip')).to_be_focused()
                expect(picks).to_contain_text('It may also know things from chats it used before.')
                self.page.keyboard.press('Space')
                expect(picks).to_contain_text('Once it has read something from outside, or you pasted in a longer text, the agent asks you before it uses a site, even one you already allow. What this chat remembers from another stays here when you take the tick away.')
                expect(self.dialog).to_contain_text('From your next message, this chat may use what’s ticked.')
                self.assertEqual(self.page.evaluate(WIDE), [], 'all of it is in sight, side to side')
                self.assertEqual(self.asked(), [])
                change.click()
                says = self.dialog.get_by_role('status').filter(has_text='This chat is separate now, and may use “Garden” and “Trip”, from your next message.')
                expect(says).to_be_in_viewport()
                expect(change).to_be_disabled()
                expect(self.choice('uses')).to_be_focused()
                self.assertEqual(self.asked(), [['set_memory', 'chat-1', 'separate', 'chat-garden', 'chat-trip']])
                self.page.keyboard.press('Escape')
                expect(self.dialog).to_have_count(0)
                # In the list it says so, and pressing that opens the choice, not the chat.
                self.row('Taxes').get_by_role('button', name='Uses others: memory in “Taxes”').click()
                expect(self.pick('Garden')).to_be_checked()
                expect(self.pick('Main chat')).not_to_be_checked()
                self.assertFalse(self.page.url.endswith('#chat/chat-1'))
                self.page.keyboard.press('Escape')
                self.go('Taxes')
                expect(self.words).to_contain_text('Hatchling can also look in “Garden” and “Trip” here, as you picked. It only reads there.')
                expect(self.words).not_to_contain_text('isn’t given anything')
                self.page.locator('#chat-separate').click()
                # All of it taken away, it's a separate chat like any other, and what it took over isn't said to be gone.
                self.pick('Garden').uncheck()
                self.pick('Trip').uncheck()
                expect(self.dialog).to_contain_text('What it remembered from there stays in it too.')
                change.click()
                expect(self.dialog.get_by_role('status').filter(has_text='uses no other, from your next message')).to_be_visible()
                expect(self.choice('separate')).to_be_checked()
                expect(picks).to_have_count(0)
                self.assertEqual(self.asked()[1:], [['set_memory', 'chat-1', 'separate']])
                self.page.keyboard.press('Escape')
                expect(self.page.locator('#chat-separate')).to_have_text('Separate')

    def test_a_pick_that_cant_be_is_said_there_and_the_other_ticks_stay(self):
        self.open(APART, GARDEN, TRIP)
        self.manage('Taxes', 'Memory')
        self.choice('uses').check()
        self.pick('Garden').check()
        self.pick('Trip').check()
        change, says = self.dialog.get_by_role('button', name='Change'), self.dialog.get_by_role('alert')
        self.broker('broker.stuck(true);')
        change.click()
        expect(says).to_have_text('That couldn’t be kept, so nothing changed.')
        expect(change).to_be_enabled()
        expect(change).to_be_focused()
        expect(self.pick('Garden')).to_be_checked()
        expect(self.pick('Trip')).to_be_checked()
        # Deleted on another device, which this window wasn't told of yet: once it is, it's said which.
        self.broker("broker.stuck(false); broker.chats.splice(2, 1);")
        change.click()
        expect(says).to_have_text('“Trip” can’t be used any more, so the tick is gone.')
        expect(self.pick('Trip')).to_have_count(0)
        expect(self.pick('Garden')).to_be_checked()
        expect(self.row('Taxes').get_by_text('Uses others')).to_have_count(0)
        change.click()
        expect(self.dialog.get_by_role('status').filter(has_text='may use “Garden”, from')).to_be_visible()
        expect(says).to_have_text('')
        self.assertEqual([asked[3:] for asked in self.asked()], [['chat-garden', 'chat-trip'], ['chat-garden', 'chat-trip'], ['chat-garden']])

    def test_a_connection_lost_while_it_is_kept_never_says_it_was(self):
        for is_done in (False, True):
            with self.subTest(is_done=is_done):
                self.open(APART, GARDEN)
                self.manage('Taxes', 'Memory')
                self.choice('uses').check()
                self.pick('Garden').check()
                self.broker(f'broker.loses({json.dumps(is_done)});')
                self.dialog.get_by_role('button', name='Change').click()
                expect(self.dialog.get_by_role('alert')).to_have_text('The connection closed before Hatchling answered. It may still have been received.')
                expect(self.dialog).not_to_contain_text('This chat is separate now')
                expect(self.pick('Garden')).to_be_checked()
                self.broker('broker.away(false);')
                if is_done:
                    # The list says so now, and only then the app.
                    expect(self.dialog.get_by_role('status').filter(has_text='This chat is separate now, and may use what’s ticked.')).to_be_visible()
                    expect(self.dialog.get_by_role('button', name='Change')).to_be_disabled()
                    expect(self.row('Taxes')).to_contain_text('Uses others')
                else:
                    # The list, read again, settles it.
                    expect(self.dialog.get_by_role('alert')).to_have_text('Hatchling is connected again, and this wasn’t changed. You can try again.')
                    expect(self.dialog.locator('#chat-memory-retry')).to_have_count(0)
                    expect(self.dialog.get_by_role('button', name='Change')).to_be_enabled()
                    expect(self.dialog).not_to_contain_text('This chat is separate now')
                    expect(self.row('Taxes')).not_to_contain_text('Uses others')
                expect(self.pick('Garden')).to_be_checked()

    def test_the_list_of_what_it_may_use_changes_while_the_dialog_is_open(self):
        many = [{**GARDEN, 'chat_id': f'chat-m{at}', 'title': f'Chat {at}'} for at in range(29)]
        self.open(APART, *many, GARDEN, TRIP)
        self.manage('Taxes', 'Memory')
        self.choice('uses').check()
        self.pick('Trip').check()
        self.pick('Chat 0').first.check()
        self.pick('Chat 0').first.focus()
        list_ = self.dialog.locator('.chat-picks-list')
        at = list_.evaluate('one => one.scrollTop')
        self.assertGreater(at, 0)
        self.broker("broker.elsewhere(chats => { chats.splice(5, 1); chats[1] = { ...chats[1], title: 'Renamed' }; });")
        expect(self.pick('Renamed')).to_be_focused()
        expect(self.pick('Renamed')).to_be_checked()
        expect(self.pick('Renamed')).to_be_in_viewport()
        expect(self.pick('Trip')).to_be_checked()
        self.assertLess(abs(list_.evaluate('one => one.scrollTop') - at), 90, 'it stays where it was, but for the line that went')
        expect(self.dialog.get_by_role('alert')).to_have_text('')
        # It uses others now, so its tick goes, and which is said.
        self.broker("broker.elsewhere(chats => { chats[chats.length - 1] = { ...chats.at(-1), uses: ['local'] }; });")
        expect(self.dialog.get_by_role('alert')).to_have_text('“Trip” can’t be used any more, so the tick is gone.')
        expect(self.pick('Trip')).to_be_disabled()
        expect(self.pick('Trip')).not_to_be_checked()
        # One lets this one be used: it can't use others itself then.
        self.broker("broker.elsewhere(chats => { chats[chats.length - 1] = { ...chats.at(-1), uses: ['chat-1'] }; });")
        expect(self.choice('uses')).to_be_disabled()
        expect(self.choice('separate')).to_be_checked()
        expect(self.choice('separate')).to_be_focused()
        expect(self.dialog).to_contain_text('You let “Trip” use this chat, so it can’t use others itself. Take the tick away there first.')
        self.assertEqual(self.asked(), [])

    def test_a_chat_made_separate_or_deleted_says_which_chats_lose_it(self):
        self.open({**APART, 'uses': ['chat-garden', 'chat-trip'], 'used_others': True}, GARDEN, TRIP)
        self.manage('Garden', 'Memory')
        self.choice('separate').check()
        expect(self.dialog).to_contain_text('You let “Taxes” use this chat, and that ends. You can tick this chat there again.')
        self.assertEqual(self.asked(), [])
        self.dialog.get_by_role('button', name='Change').click()
        expect(self.dialog.get_by_role('status').filter(has_text='This chat is separate now, from your next message. “Taxes” can’t use it any more.')).to_be_visible()
        self.page.keyboard.press('Escape')
        self.manage('Taxes', 'Memory')
        expect(self.pick('Garden')).not_to_be_checked()
        expect(self.pick('Trip')).to_be_checked()
        self.page.keyboard.press('Escape')
        self.manage('Trip', 'Delete chat')
        expect(self.dialog).to_contain_text('You let “Taxes” use this chat, and that ends. What was remembered there from here stays there.')
        self.dialog.get_by_role('button', name='Delete chat').click()
        expect(self.row('Trip')).to_have_count(0)
        expect(self.row('Taxes').locator('.chat-separate')).to_have_text('Separate')

    def test_activity_and_the_answer_name_the_chats_something_was_from(self):
        self.open({**APART, 'uses': ['shared', 'chat-garden'], 'used_others': True}, GARDEN)
        self.go('Taxes')
        self.broker("""
            broker.chat('chat-1', 'm1', 'agent', 'It’s due in April.', { run: 'run-1' });
            broker.tell({ kind: 'activity', state: 'success', event: { event: 'run_summary', event_id: 's1', run_id: 'run-1', ts: '2026-12-27T12:00:00Z', cell_id: 'run-1', chat: true, chat_id: 'chat-1', tools: [], model_calls: 1, model_calls_refused: 0, peak_input_tokens: 5000, output_tokens: 40, looked_in: ['chat-garden', 'shared', 'chat-gone'] } });
        """)
        expect(self.words).to_contain_text('Given something from “Garden”, your shared chats and a chat that’s gone.')
        expect(self.page.locator('body')).not_to_contain_text('chat-garden')
        self.broker("broker.elsewhere(chats => { chats[1] = { ...chats[1], title: 'Yard' }; });")
        expect(self.words).to_contain_text('Given something from “Yard”, your shared chats')
        self.words.get_by_role('button', name='View evidence').click()
        expect(self.dialog).to_contain_text('Used no tools, and was given something from other chats.')
        self.dialog.get_by_text('Was given something from other chats', exact=True).first.click()
        expect(self.dialog.locator('#activity-selected-report')).to_contain_text('The run was given something from “Yard”, your shared chats and a chat that’s gone, as you let its chat use that.')

    def test_an_answer_says_which_chats_its_earlier_answers_came_from(self):
        self.open(TAXES, GARDEN)
        self.go('Taxes')
        self.broker("""
            broker.chat('chat-taxes', 'm1', 'agent', 'I suggested Kittiwake there.', { run: 'run-1' });
            broker.tell({ kind: 'activity', state: 'success', event: { event: 'run_summary', event_id: 's1', run_id: 'run-1', ts: '2026-12-28T12:00:00Z', cell_id: 'run-1', chat: true, chat_id: 'chat-taxes', tools: [{ tool: 'memory_recall', done: 1, asked: 0, refused: 0, failed: 0 }], said: 1, answers: 1, answered_in: ['chat-garden'], model_calls: 1, model_calls_refused: 0, peak_input_tokens: 5000, output_tokens: 40 } });
        """)
        line = self.words.get_by_text('Given 1 of its earlier answers, from “Garden”.')
        expect(line).to_be_visible()
        # On a phone's width it wraps, and nothing of it is cut off.
        self.page.set_viewport_size({'width': 360, 'height': 740})
        expect(line).to_be_visible()
        seen = line.evaluate("""one => {
            const box = one.getBoundingClientRect();
            return { left: box.left, right: box.right, wide: innerWidth, cut: one.scrollWidth - one.clientWidth, page: document.documentElement.scrollWidth - innerWidth };
        }""")
        self.assertGreaterEqual(seen['left'], 0)
        self.assertLessEqual(seen['right'], seen['wide'])
        self.assertLessEqual(max(seen['cut'], seen['page']), 0)
        expect(self.page.locator('body')).not_to_contain_text('chat-garden')

    def test_words_written_while_it_was_separate_are_the_owners_again_once_it_shares(self):
        self.open({**TAXES, 'memory': 'separate'})
        self.go('Taxes')
        # Another window sets it, and this one doesn't know yet.
        self.broker("broker.chats[0] = { ...broker.chats[0], memory: 'shared' };")
        self.box.fill('It’s on Friday')
        self.box.press('Enter')
        expect(self.box).to_have_value('It’s on Friday')
        expect(self.page.locator('main')).to_contain_text('Your message is back here, unsent: you wrote it while this chat was separate, and this chat shares its memory now. Send it again if you want it here.')
        expect(self.words).not_to_contain_text('It’s on Friday')
        self.broker('broker.elsewhere(() => undefined);')
        expect(self.row('Taxes').locator('.chat-separate')).to_have_count(0)
        self.page.keyboard.press('Enter')
        expect(self.words).to_contain_text('It’s on Friday')
        self.assertEqual(self.asked(), [[what, 'chat-taxes', 'It’s on Friday'] for what in ('refused', 'send')])

    def test_the_memory_page_says_which_chats_keep_something_and_not_what(self):
        self.open({**TAXES, 'chat_id': 'chat-1', 'memory': 'separate'}, GARDEN)
        self.page.evaluate("() => { location.hash = '#memory'; }")
        says = self.page.locator('.chats-keeping')
        expect(says).to_have_text('Kept in a chat of its own, and not listed here: Taxes')
        expect(self.page.locator('.memory-page')).not_to_contain_text('surprise')
        says.get_by_role('button', name='Taxes').click()
        expect(self.dialog.locator('.chat-memory-entry')).to_have_count(2)

    def test_what_was_written_in_one_that_is_not_open_goes_with_it(self):
        self.open(TAXES)
        self.go('Taxes')
        self.box.fill('Not yet')
        self.go('Main chat')
        leaves = "() => window.dispatchEvent(new Event('beforeunload', { cancelable: true }))"
        self.assertFalse(self.page.evaluate(leaves), 'leaving would lose what was written')
        self.manage('Taxes', 'Delete chat')
        expect(self.dialog).to_contain_text('and what you’ve written and not sent.')
        self.dialog.get_by_role('button', name='Delete chat').click()
        expect(self.names).to_have_count(0)
        self.assertTrue(self.page.evaluate(leaves), 'nothing of it is left')

    def test_as_many_as_there_can_be_is_said_and_the_name_is_kept(self):
        self.open(TAXES, GARDEN, {**TAXES, 'chat_id': 'chat-third', 'title': 'Third'})
        self.page.get_by_role('button', name='New side chat').click()
        self.dialog.get_by_role('textbox').fill('Fourth')
        self.dialog.get_by_role('button', name='Create side chat').click()
        # In the dialog, as what's behind it can't be reached or heard.
        expect(self.dialog.get_by_role('alert')).to_contain_text('as many side chats as there can be')
        expect(self.page.locator('.toast')).to_have_count(0)
        expect(self.dialog.get_by_role('textbox')).to_have_value('Fourth')
        self.broker("broker.chats.pop();")
        self.dialog.get_by_role('button', name='Create side chat').click()
        expect(self.dialog).to_have_count(0)

    def test_each_is_a_conversation_of_its_own_and_a_message_says_what_it_waits_for(self):
        self.open(TAXES)
        self.go('Taxes')
        self.send('Sort these')
        self.broker("broker.status('working', 'chat-taxes');")
        expect(self.page.locator('#stop-turn')).to_be_visible()
        self.box.fill('half a thought')
        self.go('Main chat')
        expect(self.box).to_have_value('')
        expect(self.words).not_to_contain_text('Sort these')
        expect(self.row('Taxes').locator('.chat-mark.is-working')).to_be_visible()
        expect(self.page.get_by_role('button', name='Taxes', exact=True)).to_have_attribute('aria-description', 'Hatchling is working.')
        expect(self.page.locator('.turn-state')).to_have_count(0)
        # One run goes at a time: this one waits, and there's nothing here to stop.
        self.send('And this')
        self.broker("broker.status('working', 'local', 'chat-taxes');")
        waits = self.page.locator('#waits-for-chat')
        expect(waits).to_contain_text('Waiting for the agent to finish in “Taxes”')
        expect(self.page.locator('#stop-turn')).to_be_hidden()
        self.settle()
        waits.get_by_role('button', name='Open that chat').click()
        expect(self.box).to_have_value('half a thought')
        expect(waits).to_have_count(0)
        self.box.fill('')
        self.page.locator('#stop-turn').click()
        expect(self.page.locator('#stop-turn')).to_be_hidden()
        self.assertEqual(self.asked()[-1], ['stop', 'chat-taxes', ''])
        self.broker("broker.status('working', 'local');")
        main = self.page.get_by_role('button', name='Main chat', exact=True)
        expect(main.locator('.chat-mark.is-working')).to_be_visible()
        expect(main).to_have_attribute('aria-description', 'Hatchling is working.')
        # The answer comes in its own chat, and says so in the list till it's read.
        self.broker("broker.chat('local', 'answer', 'agent', 'All done.'); broker.status('idle', 'local');")
        expect(main.locator('.unread-dot')).to_be_visible()
        expect(main).to_have_attribute('aria-description', 'Unread.')
        expect(self.words).not_to_contain_text('All done.')
        self.go('Main chat')
        expect(self.words).to_contain_text('All done.')
        expect(main.locator('.unread-dot')).to_have_count(0)

    def test_after_a_break_it_is_connected_again_by_itself_and_claims_nothing_meanwhile(self):
        self.open(TAXES, GARDEN)
        self.go('Taxes')
        self.send('Sort these')
        self.broker("broker.status('working', 'chat-taxes'); broker.status('working', 'local', 'chat-taxes');")
        stop, banner = self.page.locator('#stop-turn'), self.page.locator('.connection-banner')
        main = self.page.get_by_role('button', name='Main chat', exact=True)
        expect(stop).to_be_visible()
        expect(self.page.locator('.turn-elapsed')).to_have_count(1)
        expect(main.locator('.chat-mark.is-waiting')).to_be_visible()
        self.page.locator('#context-tab-activity').click()
        run, status = self.page.locator('.activity-entry').filter(has_text='Sort these'), self.page.locator('.agent-status')
        expect(run).to_have_attribute('data-state', 'running')
        self.broker('broker.away(true);')
        expect(run).to_have_attribute('data-state', 'interrupted')
        expect(run).to_contain_text('Nothing heard of it since the connection was lost.')
        # Whether it's still going can't be seen from here, and it can't be stopped.
        expect(self.page.locator('.turn-state')).to_have_text('Hatchling was working when the connection ended. You’ll see what came of it once the app is connected again.')
        expect(stop).to_be_hidden()
        expect(self.page.locator('.turn-elapsed')).to_have_count(0)
        expect(main.locator('.chat-mark')).to_have_count(0)
        expect(banner).to_contain_text('The app keeps trying.')
        self.box.fill('One more')
        self.box.press('Enter')
        self.assertEqual([one[0] for one in self.asked()], ['send'], 'what is sent waits for the connection')
        # The network is back: nobody presses anything.
        self.broker('broker.away(false);')
        expect(banner).to_have_count(0)
        # Hatchling said nothing of the job since: no end of it was missed, so it can be stopped.
        expect(self.page.locator('#turn-unseen')).to_have_text('Hatchling was working when the connection ended, and hasn’t said since that it’s done.')
        expect(stop).to_be_visible()
        expect(self.page.locator('.turn-elapsed')).to_have_count(0)
        expect(status).to_have_text('Not known now')
        self.broker("broker.status('working', 'chat-taxes');")
        expect(self.page.locator('#turn-unseen')).to_have_count(0)
        expect(run).to_have_attribute('data-state', 'running')
        expect(status).not_to_have_text('Not known now')
        expect(stop).to_be_visible()
        expect(self.page.locator('.turn-elapsed')).to_have_count(1)
        expect(self.words).to_contain_text('One more')
        self.page.wait_for_function("() => window.__broker.asked.length === 2")
        self.assertEqual(self.asked()[-1], ['send', 'chat-taxes', 'One more'])

    def unread(self):
        # Found by the chat's own name, which what's new in it doesn't change.
        named = self.page.get_by_role('button', name='Taxes', exact=True)
        return self.page.locator('.chat-nav-row').filter(has=named).locator('.unread-dot')

    def test_what_is_said_below_what_is_in_sight_is_unread_until_the_end_is_seen(self):
        self.open(TAXES)
        self.go('Taxes')
        self.broker("for (let at = 0; at < 40; at++) broker.chat('chat-taxes', `m${at}`, 'user', `Line ${at}`);")
        expect(self.words).to_contain_text('Line 39')
        # The list's own row shows its menu in the dot's place, while the owner is there.
        self.box.click()
        self.words.evaluate('node => { node.scrollTop = 0; }')
        self.broker("broker.chat('chat-taxes', 'answer', 'agent', 'All sorted.');")
        expect(self.words).to_contain_text('All sorted.')
        expect(self.unread()).to_be_visible()
        expect(self.page.get_by_role('button', name='Taxes', exact=True)).to_have_attribute('aria-description', 'Unread.')
        self.words.evaluate('node => { node.scrollTop = node.scrollHeight; }')
        expect(self.unread()).to_have_count(0)

    def test_what_is_said_behind_a_dialog_is_unread_until_the_dialog_is_gone(self):
        self.open(TAXES)
        self.go('Taxes')
        self.manage('Taxes', 'Rename chat')
        expect(self.dialog).to_have_count(1)
        self.broker("broker.chat('chat-taxes', 'answer', 'agent', 'All sorted.');")
        expect(self.words).to_contain_text('All sorted.')
        # What's behind a dialog has no role for who looks: only the dot itself is asked for.
        expect(self.row('Taxes').locator('.unread-dot')).to_have_count(1)
        self.page.keyboard.press('Escape')
        expect(self.dialog).to_have_count(0)
        expect(self.unread()).to_have_count(0)
        expect(self.page.get_by_role('button', name='Taxes', exact=True)).not_to_have_attribute('aria-description', 'Unread.')

    def test_what_the_agent_asks_is_answered_in_its_chat_and_said_in_the_others(self):
        self.open(TAXES, GARDEN)
        self.broker("broker.chat('chat-taxes', 'm1', 'user', 'Look it up'); broker.status('working', 'chat-taxes'); broker.ask('ask-1', 'chat-taxes');")
        expect(self.row('Taxes').locator('.chat-mark.is-asking')).to_be_visible()
        expect(self.page.get_by_role('button', name='Taxes', exact=True)).to_have_attribute('aria-description', 'Waiting for your answer.')
        hint = self.page.locator('#asked-elsewhere')
        expect(hint).to_contain_text('Hatchling needs your answer in “Taxes”.')
        self.broker("broker.ask('ask-2', 'chat-garden');")
        expect(hint).to_contain_text('Hatchling needs your answer in “Garden” and one more chat.')
        self.send('Meanwhile')
        self.broker("broker.status('working', 'local', 'chat-taxes');")
        expect(self.page.locator('#waits-for-chat')).to_contain_text('The agent asks you something in “Taxes”. Your message goes once it’s done there.')
        expect(hint).to_contain_text('Hatchling needs your answer in “Garden”.')
        self.settle()
        self.page.locator('#waits-for-chat').get_by_role('button', name='Review').click()
        expect(self.page.locator('.conversation-toolbar')).to_contain_text('Taxes')
        self.settle()
        self.page.locator('#approval-once-ask-1').click()
        expect(self.page.locator('#approval-once-ask-1')).to_have_count(0)
        self.assertEqual(self.asked()[-1], ['decide', 'ask-1', 'approve'])
        expect(self.row('Garden').locator('.chat-mark.is-asking')).to_be_visible()

    def test_a_block_made_elsewhere_ends_what_waits_in_a_side_chat_there(self):
        self.open(TAXES)
        self.go('Taxes')
        self.send('Look it up')
        self.broker("broker.status('working', 'chat-taxes'); broker.ask('ask-1', 'local'); broker.ask('ask-2', 'chat-taxes', 15); broker.ask('ask-3', 'chat-taxes', 15);")
        line, card = self.page.locator('#waits-for-owner'), self.page.locator('[id^="approval-once-ask-"]')
        expect(line).to_have_text('Waiting for your answer')
        expect(card).to_have_count(1)
        self.broker("broker.blocked('ask-2', 'ask-3');")
        expect(card).to_have_count(0)
        expect(line).to_have_count(0)
        self.page.locator('#context-tab-approvals').click()
        for asked, said in (('ask-1', 'Pending approval'), ('ask-2', 'Declined'), ('ask-3', 'Cancelled')):
            expect(self.page.locator(f'#approval-record-{asked} .approval-meta')).to_contain_text(said)
        # What it doesn't cover waits on in its own chat.
        self.go('Main chat')
        expect(self.page.locator('#approval-once-ask-1')).to_be_visible()
        self.assertEqual([one for one in self.asked() if one[0] == 'decide'], [])

    def stands_alike(self, many):
        # Each in the middle of its line, all under each other.
        spots = self.page.locator('.chat-mark').evaluate_all('''nodes => nodes.map(node => {
            const seen = node.firstElementChild.getBoundingClientRect(), line = node.parentElement.getBoundingClientRect();
            return [seen.left + seen.width / 2, seen.top + seen.height / 2 - line.top - line.height / 2];
        })''')
        self.assertEqual(len(spots), many)
        for across, off in spots:
            self.assertAlmostEqual(across, spots[0][0], delta=.6)
            self.assertAlmostEqual(off, 0, delta=1)

    def test_each_mark_in_the_list_has_a_shape_of_its_own_in_the_same_place(self):
        self.open(TAXES, GARDEN, *({'chat_id': f'chat-{name.lower()}', 'title': name, 'opened_at': 1788000000, 'memory': 'shared'} for name in ('Oslo', 'Books')))
        states = {'Taxes': ('is-working', 'Hatchling is working.'), 'Garden': ('is-waiting', 'Waiting its turn.'), 'Oslo': ('is-asking', 'Waiting for your answer.'), 'Books': ('is-new', 'Unread.')}
        self.broker("broker.status('working', 'chat-taxes'); broker.status('working', 'chat-garden', 'chat-taxes'); broker.ask('ask-1', 'chat-oslo'); broker.chat('chat-books', 'm1', 'agent', 'All read.');")
        for name, (state, said) in states.items():
            expect(self.row(name).locator(f'.chat-mark.{state}')).to_be_visible()
            expect(self.page.get_by_role('button', name=name, exact=True)).to_have_attribute('aria-description', said)
        # Without their colors they're four, and the one that turns stands still for whoever asks for less motion.
        self.assertEqual(self.page.locator('.chat-mark').evaluate_all("nodes => new Set(nodes.map(node => node.innerHTML)).size"), 4)
        self.assertEqual(self.page.locator('.chat-mark').evaluate_all("nodes => nodes.flatMap(node => node.getAnimations({ subtree: true })).length"), 0)
        self.stands_alike(4)
        self.go('Books')
        self.broker("broker.status('working', 'local', 'chat-taxes');")
        expect(self.page.locator('.main-chat-link .chat-mark.is-waiting')).to_be_visible()
        self.box.click()
        self.stands_alike(4)

    def test_a_run_that_waits_for_the_owner_says_so_and_counts_no_time(self):
        self.open(TAXES)
        self.go('Taxes')
        self.send('Look it up')
        self.broker("broker.status('working', 'chat-taxes');")
        line, time = self.page.locator('.turn-state'), self.page.locator('.turn-elapsed')
        expect(time).to_have_count(1)
        hours = lambda: int(time.inner_text().split()[1])
        before = hours()
        # What it asks to remember holds it up in nothing.
        self.broker("broker.ask('ask-1', 'chat-taxes');")
        expect(self.page.locator('#approval-once-ask-1')).to_be_visible()
        expect(time).to_have_count(1)
        self.settle()
        self.page.locator('#approval-once-ask-1').click()
        expect(self.page.locator('#approval-once-ask-1')).to_have_count(0)
        self.broker("broker.ask('ask-2', 'chat-taxes', 15);")
        expect(line).to_have_text('Waiting for your answer')
        expect(time).to_have_count(0)
        expect(self.page.locator('#stop-turn')).to_be_visible()
        self.settle()
        self.broker("broker.later(3);")
        self.page.locator('#approval-once-ask-2').click()
        expect(time).to_have_count(1)
        self.assertIn(before - hours(), (2, 3), 'the three hours it waited are left out')
        expect(line).not_to_contain_text('Waiting for your answer')

    def test_the_way_to_the_chat_it_waits_for_is_clear_of_the_message_above(self):
        for width in (1280, 390):
            with self.subTest(width=width):
                self.open(TAXES, width=width)
                self.send('And this')
                self.broker("broker.status('working', 'local', 'chat-taxes');")
                expect(self.page.locator('#open-waited-chat')).to_be_visible()
                room = self.page.evaluate('''() => {
                    const buttons = [...document.querySelectorAll('.message-row:last-child button')].map(node => node.getBoundingClientRect().bottom);
                    return document.querySelector('#open-waited-chat').getBoundingClientRect().top - Math.max(...buttons);
                }''')
                self.assertGreaterEqual(room, 0)

    def test_on_a_narrow_screen_the_list_opens_beside_the_rail_and_over_the_chat(self):
        for width in (320, 390, 768):
            with self.subTest(width=width):
                self.open(TAXES, width=width)
                # Found and measured in one step: a draw as the page connects puts another part in its place, and the one before has no size.
                sides = lambda part: self.page.evaluate('part => { const { left, right } = document.querySelector(part).getBoundingClientRect(); return [left, right]; }', part)
                chat = sides('.main-region')
                self.assertEqual(chat[1], width)
                self.page.get_by_role('button', name='Toggle navigation').click()
                expect(self.names).to_have_text(['Taxes'])
                expect(self.names).to_be_visible()
                rail, panel = sides('.icon-rail'), sides('.navigation-panel')
                self.assertEqual(panel[0], rail[1])
                self.assertLessEqual(panel[1], width)
                self.assertEqual(sides('.main-region'), chat, 'the chat behind it keeps its width')
                # Pressed beside the list, what's behind it is there again.
                if panel[1] < width:
                    self.page.mouse.click((panel[1] + width) / 2, 420)
                    expect(self.names).to_have_count(0)

    def test_files_and_calls_are_in_the_main_chat_and_a_side_chat_says_so(self):
        self.open(TAXES)
        self.go('Taxes')
        self.box.fill('Look at this')
        for press, says in ((self.page.locator('.give-file-button'), 'Files go in the main chat'), (self.page.locator('#call-start'), 'Calls are in the main chat')):
            press.click()
            expect(self.dialog).to_contain_text(says)
            expect(self.dialog).to_contain_text('What you’ve written here stays.')
            self.page.keyboard.press('Escape')
            expect(self.dialog).to_have_count(0)
        self.page.locator('.give-file-button').click()
        self.dialog.get_by_role('button', name='Open Main chat').click()
        with self.page.expect_file_chooser():
            self.page.locator('.give-file-button').click()
        self.go('Taxes')
        expect(self.box).to_have_value('Look at this')

    def test_a_folder_and_files_dropped_on_a_side_chat_are_answered_once(self):
        self.open(TAXES)
        self.go('Taxes')
        self.page.evaluate("""() => {
            const item = (name, isDirectory) => ({ kind: 'file', getAsFile: () => new File(['x'], name), webkitGetAsEntry: () => ({ isDirectory }) });
            const drop = new Event('drop', { bubbles: true, cancelable: true });
            document.querySelector('.chat-view').dispatchEvent(Object.assign(drop, { dataTransfer: { types: ['Files'], items: [item('letters', true), item('a.txt', false)] } }));
        }""")
        expect(self.dialog).to_have_count(1)
        expect(self.dialog).to_contain_text('Files go in the main chat')

    def test_one_deleted_on_another_device_gives_back_what_was_not_sent(self):
        self.open(TAXES, GARDEN)
        self.go('Taxes')
        self.send('Sort these')
        self.box.fill('And then')
        self.broker("broker.elsewhere(chats => chats.splice(0, 1));")
        expect(self.dialog).to_contain_text('“Taxes” was deleted')
        kept = self.dialog.get_by_role('textbox')
        expect(kept).to_have_value('And then')
        # Whoever is still typing, and sends it, loses nothing by that.
        expect(kept).to_be_focused()
        for key in ('Enter', 'x', 'Escape', 'Escape'):
            self.page.keyboard.press(key)
        self.dialog.get_by_role('button', name='Close “Taxes” was deleted').click(force=True)
        expect(kept).to_have_value('And then')
        # Nor by closing the app, though a part of it was copied.
        leaves = "() => window.dispatchEvent(new Event('beforeunload', { cancelable: true }))"
        copied = "(to) => { const box = document.querySelector('dialog textarea'); box.setSelectionRange(0, to); box.dispatchEvent(new Event('copy', { bubbles: true })); }"
        self.assertFalse(self.page.evaluate(leaves), 'leaving would lose what was not sent')
        self.page.evaluate(copied, 3)
        self.assertFalse(self.page.evaluate(leaves), 'a part of it is not it')
        self.settle()
        self.dialog.get_by_role('button', name='Discard').click()
        expect(self.dialog).to_have_count(0)
        self.assertTrue(self.page.evaluate(leaves), 'the owner let it go')
        expect(self.names).to_have_text(['Garden'])
        self.assertTrue(self.page.url.endswith('#chat/main'))
        expect(self.box).to_have_value('')
        expect(self.box).not_to_be_focused()
        expect(self.words).not_to_contain_text('Sort these')
        self.broker("broker.elsewhere(chats => chats.splice(0, 1));")
        expect(self.page.locator('.toast').last).to_contain_text('“Garden” was deleted on another device.')
        expect(self.dialog).to_have_count(0)
        # Its address leads to the main chat, and says why.
        self.page.evaluate("() => { location.hash = '#chat/chat-garden'; }")
        expect(self.page.locator('.toast').last).to_contain_text('That conversation is no longer available.')
        self.page.wait_for_function("() => location.hash === '#chat/main'")

    def choose_a_model(self):
        self.broker('broker.models();')
        self.page.locator('#model-menu-trigger').click()
        self.page.locator('#model-menu').get_by_text('qwen3.5:9b', exact=True).click()
        self.page.wait_for_function('() => window.__broker.choosing()')

    def test_a_message_that_waits_for_a_model_is_back_in_its_own_chat_or_goes_there(self):
        for is_taken in (False, True):
            self.open(TAXES, GARDEN)
            self.go('Taxes')
            self.choose_a_model()
            self.send('Sort these')
            expect(self.page.locator('.outbox-row')).to_contain_text('Queued · waiting for the model to change')
            self.go('Main chat')
            self.box.fill('For the main one')
            self.broker(f"broker.chosen({'true' if is_taken else 'false'});")
            if is_taken:
                self.page.wait_for_function('() => window.__broker.asked.length === 1')
                self.assertEqual(self.asked(), [['send', 'chat-taxes', 'Sort these']])
            else:
                expect(self.page.locator('.toast').last).to_contain_text('Your message wasn’t sent. It’s in its message box again, in “Taxes”, with why.')
            expect(self.box).to_have_value('For the main one')
            self.go('Taxes')
            expect(self.box).to_have_value('' if is_taken else 'Sort these')
            if not is_taken:
                expect(self.page.locator('#sent-back')).to_contain_text('Your message is back here, unsent: your change of model wasn’t confirmed.')
                self.assertEqual(self.asked(), [])
            self.go('Garden')
            expect(self.box).to_have_value('')
            expect(self.page.locator('#sent-back')).to_have_count(0)

    def test_a_message_back_from_a_model_as_its_chat_is_deleted_is_given_to_the_owner(self):
        for is_open in (False, True):
            self.open(TAXES, GARDEN)
            self.go('Taxes')
            self.choose_a_model()
            self.send('Sort these')
            self.box.fill('And then')
            if not is_open:
                self.go('Garden')
            # The page isn't drawn while the owner presses something: the chat is gone, and still on it, as the message comes back.
            self.page.evaluate("""async () => {
                const turns = async () => { for (let turn = 0; turn < 20; turn++) await new Promise(resolve => setTimeout(resolve)); };
                document.body.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true }));
                window.__broker.elsewhere(chats => chats.splice(0, 1));
                await turns();
                window.__broker.chosen(false);
                await turns();
                document.body.dispatchEvent(new PointerEvent('pointerup', { bubbles: true }));
            }""")
            expect(self.dialog).to_contain_text('“Taxes” was deleted')
            expect(self.dialog.get_by_role('textbox')).to_have_value('Sort these\n\nAnd then')
            self.assertEqual(self.asked(), [])
            for toast in self.page.locator('.toast').all_text_contents():
                self.assertNotIn('in its message box again', toast)
            self.settle()
            self.dialog.get_by_role('button', name='Discard').click()
            expect(self.dialog).to_have_count(0)
            expect(self.box).to_have_value('')

    def test_settings_says_which_model_answers_a_message_that_waits_for_another_chat(self):
        self.open(TAXES)
        self.broker("broker.models(); broker.status('working', 'local');")
        self.page.locator('#model-menu-trigger').click()
        self.page.locator('#model-menu').get_by_text('Model settings', exact=True).click()
        expect(self.page.locator('#use-this-model')).to_have_count(1)
        waits = self.page.locator('#model-waits')
        expect(waits).to_have_count(0)
        self.broker("broker.status('working', 'chat-taxes', 'local');")
        expect(waits).to_have_text('What you sent in “Taxes” waits its turn. The model in use then answers it.')
        self.broker("broker.status('idle', 'local'); broker.status('working', 'chat-taxes');")
        expect(waits).to_have_count(0)

    def test_one_deleted_as_another_is_pressed_gives_back_what_was_written_and_what_may_have_arrived(self):
        self.open(TAXES, GARDEN)
        self.go('Taxes')
        self.broker("broker.silent();")
        self.send('Pay the bill')
        self.send('Then the rent')
        self.box.fill('And then')
        self.manage('Taxes', 'Delete chat')
        expect(self.dialog).to_contain_text('on all your devices, the message you haven’t sent yet, what’s in its message box, and what you sent that may not have arrived.')
        self.page.keyboard.press('Escape')
        expect(self.dialog).to_have_count(0)
        at = self.names.filter(has_text='Garden').bounding_box()
        self.page.mouse.move(at['x'] + at['width'] / 2, at['y'] + at['height'] / 2)
        self.page.mouse.down()
        self.page.evaluate("""async () => {
            window.__broker.elsewhere(chats => chats.splice(0, 1));
            for (let turn = 0; turn < 20; turn++)
                await new Promise(resolve => setTimeout(resolve));
        }""")
        # Nothing moves under the press: the chat is gone, and still on the page.
        expect(self.names).to_have_count(2)
        self.page.mouse.up()
        expect(self.dialog).to_contain_text('What you hadn’t sent in it is only here now, and so is what may have arrived: Hatchling hadn’t said.')
        expect(self.dialog.get_by_role('textbox', name='What you hadn’t sent')).to_have_value('Then the rent\n\nAnd then')
        expect(self.dialog.get_by_role('textbox', name='What may have arrived')).to_have_value('Pay the bill')
        self.assertTrue(self.page.url.endswith('#chat/chat-garden'))
        self.settle()
        self.dialog.get_by_role('button', name='Discard').click()
        expect(self.dialog).to_have_count(0)
        expect(self.box).to_have_value('')

    def test_a_list_that_cannot_be_read_gives_up_no_chat(self):
        self.open(TAXES, first="window.__broker.list('unreadable');")
        expect(self.page.locator('.side-chat-list')).to_contain_text('Your side chats can’t be read.')
        self.page.evaluate("() => { location.hash = '#chat/chat-taxes'; }")
        expect(self.words).to_contain_text('This chat can’t be shown now')
        self.assertTrue(self.page.url.endswith('#chat/chat-taxes'))
        self.broker("broker.list('read');")
        self.words.get_by_role('button', name='Try again').click()
        expect(self.names).to_have_text(['Taxes'])
        expect(self.words).to_contain_text('A conversation of its own')

    def test_a_long_one_draws_only_what_is_near_and_search_leads_into_it(self):
        self.open(TAXES)
        self.broker("for (let at = 0; at < 200; at += 1) broker.chat('chat-taxes', `m${at}`, at % 2 ? 'agent' : 'user', at === 7 ? 'The marigold receipt' : `Message ${at}. `.repeat(20)); broker.chat('local', 'main-1', 'agent', 'Nothing of it here.');")
        self.go('Taxes')
        rows = self.page.locator('[data-message-id]')
        expect(rows).to_have_count(40)
        self.go('Main chat')
        expect(rows).to_have_count(1)
        self.page.keyboard.press('Control+k')
        self.page.locator('#workspace-search').fill('marigold')
        found = self.dialog.get_by_role('option').or_(self.dialog.get_by_role('button')).filter(has_text='marigold')
        expect(found).to_have_count(1)
        expect(found).to_contain_text('Taxes')
        found.click()
        expect(self.page.locator('[data-message-id="m7"]')).to_be_in_viewport()
        self.assertTrue(self.page.url.endswith('#chat/chat-taxes'))

    def test_each_long_chat_keeps_its_own_place_and_how_much_of_it_is_drawn(self):
        self.open(TAXES)
        self.broker("for (const [chat, name] of [['chat-taxes', 't'], ['local', 'm']]) for (let at = 0; at < 200; at += 1) broker.chat(chat, `${name}${at}`, at % 2 ? 'agent' : 'user', `Message ${at}. `.repeat(20));")
        rows = self.page.locator('[data-message-id]')
        box = self.page.locator('.chat-scroll')
        left = 'node => node.scrollHeight - node.scrollTop - node.clientHeight'
        self.go('Taxes')
        expect(rows).to_have_count(40)
        # Up to the older part, so that more of this one is drawn, and a little on from there.
        box.evaluate('node => { node.scrollTop = 0; }')
        self.page.wait_for_function("() => document.querySelectorAll('[data-message-id]').length > 40")
        self.settle()
        box.evaluate('node => { node.scrollTop += 200; }')
        self.settle()
        drawn, before = rows.count(), box.evaluate(left)
        self.go('Main chat')
        expect(rows.last).to_have_attribute('data-message-id', 'm199')
        expect(rows).to_have_count(40)
        self.assertLess(box.evaluate(left), 2)
        self.broker("broker.chat('local', 'm200', 'agent', 'One more in the main chat.');")
        expect(rows.last).to_have_attribute('data-message-id', 'm200')
        self.go('Taxes')
        expect(rows.last).to_have_attribute('data-message-id', 't199')
        self.settle()
        self.assertEqual(rows.count(), drawn)
        self.assertLess(abs(box.evaluate(left) - before), 3)
        self.go('Main chat')
        self.settle()
        self.assertLess(box.evaluate(left), 2)

    def test_an_answer_asked_for_in_a_chat_that_cant_come_back_says_so_in_the_main_one(self):
        self.open()
        self.broker("broker.chat('local', 'late', 'agent', 'Asked in a chat you deleted, “Taxes”. It can’t come back, as you have 32 side chats, the most there can be.\\n\\nThe rates changed.');")
        expect(self.words).to_contain_text('Asked in a chat you deleted, “Taxes”.')
        expect(self.words).to_contain_text('The rates changed.')

    def answering(self, count):
        """A chat in which `count` schedules answer."""
        when = {'every': 'cron', 'expr': '0 9 * * *', 'tz': 'UTC'}
        return {**TAXES, 'schedules': [{'id': f'sch-{n}', 'called': f'Look at the rates {n}', 'when': when} for n in range(1, count + 1)]}

    def test_a_delete_names_the_schedules_and_cancels_them_unless_told_otherwise(self):
        for keeps in (False, True):
            self.open(self.answering(2), GARDEN)
            self.manage('Taxes', 'Delete chat')
            expect(self.dialog).to_contain_text('These 2 schedules answer in it:')
            expect(self.dialog.get_by_role('listitem')).to_have_text(['Look at the rates 1Every day at 09:00 (UTC)', 'Look at the rates 2Every day at 09:00 (UTC)'])
            box = self.dialog.get_by_role('checkbox', name='Cancel them too')
            expect(box).to_be_checked()
            if keeps:
                self.dialog.get_by_text('Cancel them too').click()
                expect(box).not_to_be_checked()
            expect(self.dialog).to_contain_text('If you keep them, this chat comes back, empty, with the next answer.')
            self.dialog.get_by_role('button', name='Delete chat').click()
            expect(self.names).to_have_text(['Garden'])
            self.assertEqual(self.asked(), [['delete', 'chat-taxes', '' if keeps else 'sch-1 sch-2']])

    def test_a_delete_with_no_schedules_asks_nothing_of_them(self):
        self.open(TAXES)
        self.manage('Taxes', 'Delete chat')
        expect(self.dialog).to_contain_text('Delete “Taxes”?')
        expect(self.dialog.get_by_role('checkbox')).to_have_count(0)
        expect(self.dialog).to_contain_text('the schedules you asked for, and files Hatchling made')

    def test_a_delete_that_waits_shows_that_and_isnt_asked_once_the_owner_went_on(self):
        self.open(self.answering(1), GARDEN)
        self.broker('broker.slow();')
        self.manage('Taxes', 'Delete chat')
        button = self.row('Taxes').locator('summary')
        expect(button).to_have_attribute('aria-busy', 'true')
        expect(self.page.get_by_role('status').filter(has_text='Looking up which schedules answer in “Taxes”.')).to_have_count(1)
        # By what's known, when Hatchling doesn't say.
        expect(self.dialog).to_contain_text('This schedule answers in it:')
        self.dialog.get_by_role('button', name='Cancel', exact=True).click()
        expect(button).not_to_have_attribute('aria-busy', 'true')
        expect(button).to_be_focused()
        self.manage('Taxes', 'Delete chat')
        expect(button).to_have_attribute('aria-busy', 'true')
        self.go('Garden')
        expect(button).not_to_have_attribute('aria-busy', 'true')
        # It would be there with the end of that, drawn at one moment.
        expect(self.dialog).to_have_count(0)
        self.assertEqual(self.asked(), [])

    def test_a_delete_is_asked_with_a_document_open_beside_the_chat(self):
        # So wide that the list of chats stays beside both.
        self.open(self.answering(1), GARDEN, width=1720, height=900)
        self.page.evaluate("""async () => {
            const { SURFACE_EVENTS } = await import('/app/adapters/live/surface-fixtures.js');
            const bodies = SURFACE_EVENTS.map(one => one.body);
            window.__broker.tell(bodies.find(one => one.kind === 'artifact_listed'));
            window.__broker.tell({ ...bodies.find(one => one.kind === 'attachment'), chat_id: 'local' });
        }""")
        self.words.locator('.native-file-open').click()
        expect(self.page.locator('dialog.artifact-dock')).to_be_visible()
        self.manage('Taxes', 'Delete chat')
        # The panel is a dialog too. Found and read at one moment, once something is asked.
        open_now = self.page.wait_for_function("""() => {
            const asks = document.querySelector('dialog:modal');
            return asks && { asks: asks.textContent.includes('Delete “Taxes”?'), names: asks.textContent.includes('This schedule answers in it:'), beside: document.querySelector('dialog.artifact-dock[open]:not(:modal)') !== null };
        }""").json_value()
        self.assertEqual(open_now, {'asks': True, 'names': True, 'beside': True})
        self.assertEqual(self.asked(), [])

    def test_a_delete_with_many_schedules_can_be_read_in_a_low_window(self):
        self.open(self.answering(40), width=820, height=420)
        self.manage('Taxes', 'Delete chat')
        expect(self.dialog.get_by_role('listitem')).to_have_count(4)
        expect(self.dialog.get_by_role('listitem').last).to_have_text('and 37 more')
        press = self.dialog.get_by_role('button', name='Delete chat')
        press.scroll_into_view_if_needed()
        expect(press).to_be_in_viewport()
        self.assertTrue(self.page.evaluate('() => document.documentElement.scrollWidth <= innerWidth'))

    def test_a_deleted_chat_that_comes_back_is_in_the_list_with_its_answer(self):
        self.open(self.answering(1))
        self.go('Taxes')
        self.send('Sort these')
        self.manage('Taxes', 'Delete chat')
        self.dialog.get_by_text('Cancel it too').click()
        self.dialog.get_by_role('button', name='Delete chat').click()
        expect(self.names).to_have_count(0)
        self.broker("broker.elsewhere(chats => chats.push({ chat_id: 'chat-new', title: 'Taxes', opened_at: 1790000900, memory: 'shared' })); broker.chat('chat-new', 'b1', 'system', 'This chat came back because a schedule from it still answers here. What was in it is gone.'); broker.chat('chat-new', 'b2', 'agent', 'The rates changed.');")
        expect(self.names).to_have_text(['Taxes'])
        expect(self.row('Taxes').locator('.unread-dot')).to_have_count(1)
        self.go('Taxes')
        expect(self.words).to_contain_text('This chat came back because a schedule from it still answers here.')
        expect(self.words).to_contain_text('The rates changed.')
        expect(self.words).not_to_contain_text('Sort these')

    def test_on_a_phone_the_words_and_the_ways_fit(self):
        self.open(TAXES, width=360, height=740)
        self.page.evaluate("() => { location.hash = '#chat/chat-taxes'; }")
        expect(self.words).to_contain_text('A conversation of its own')
        self.broker("broker.chat('local', 'm1', 'user', 'x'); broker.status('working', 'local'); broker.chat('chat-taxes', 'm2', 'user', 'Next'); broker.status('working', 'chat-taxes', 'local'); broker.ask('ask-1', 'chat-taxes'); broker.ask('ask-2', 'local');")
        expect(self.page.locator('#waits-for-chat')).to_contain_text('The agent asks you something in the main chat. Your message goes once it’s done there.')
        way = self.page.locator('#open-waited-chat')
        way.scroll_into_view_if_needed()
        expect(way).to_be_in_viewport()
        self.assertTrue(self.page.evaluate('() => document.documentElement.scrollWidth <= innerWidth'))


if __name__ == '__main__':
    unittest.main(verbosity=2)
