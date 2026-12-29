// What a call looks like (#1376): a ring of its own for each thing the call is
// doing, a halo that follows the sound that's really there and is still where
// there's none, and the form the window has room for. Over stand-ins that
// record what's moved.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
class FakeElement {
    attributes = new Map();
    childNodes = [];
    style = Object.defineProperty({}, 'setProperty', { value(name, value) { this[name] = value; } });
    isConnected = true;
    constructor(tag) { this.tagName = tag; }
    setAttribute(name, value) { this.attributes.set(name, value); }
    addEventListener() { }
    append(...nodes) { this.childNodes.push(...nodes); }
    animate(frames, options) {
        const turn = { frames, options, playState: 'running', plays: 0, play() { this.playState = 'running'; this.plays++; }, cancel() { this.playState = 'idle'; } };
        turns.push(turn);
        return turn;
    }
    get lastElementChild() { return this.childNodes.at(-1); }
    get all() { return [this, ...this.childNodes.filter(child => child instanceof FakeElement).flatMap(child => child.all)]; }
    is(name) { return (this.attributes.get('class') ?? '').split(' ').includes(name); }
}
const turns = [];
const listened = () => {
    const listeners = new Set();
    return { listeners, addEventListener: (_, one) => { listeners.add(one); }, removeEventListener: (_, one) => { listeners.delete(one); }, tell() { listeners.forEach(one => one()); } };
};
const reduced = Object.assign(listened(), { matches: false });
const classes = new Set();
globalThis.Node = globalThis.HTMLElement = FakeElement;
globalThis.matchMedia = query => { assert.equal(query, '(prefers-reduced-motion: reduce)'); return reduced; };
globalThis.document = Object.assign(listened(), { hidden: false, body: { classList: { contains: name => classes.has(name) } }, createElement: tag => new FakeElement(tag), createElementNS: (_, tag) => new FakeElement(tag), createTextNode: data => ({ data }) });
/** The frames asked for, and a clock that gives one of them each 16 ms. */
let frames = new Map(), clock = 0, asked = 0;
globalThis.requestAnimationFrame = then => { frames.set(++asked, then); return asked; };
globalThis.cancelAnimationFrame = id => { frames.delete(id); };
function pass(count) {
    for (let i = 0; i < count; i++) {
        const due = [...frames.values()];
        assert.ok(due.length <= 1, 'one loop, however often it’s redrawn');
        frames = new Map();
        clock += 16;
        due.forEach(then => then(clock));
    }
}
const { callButton, callForm, callNote } = await import('../../dist/app/features/chat/call.js');
const { App } = await import('../../dist/app/app/controller.js');
const { ringOf } = await import('../../dist/app/features/chat/call-ring.js');
const on = fields => ({ kind: 'on', phase: 'listening', muted: false, unsent: null, ...fields });
/** A call on the chat's page, with what's drawn of it, how often its level was asked, and the ring's own parts. */
function call(first = {}, route = 'chat', app = ctx => ctx) {
    [reduced.matches, document.hidden] = [false, false];
    // A test that leaves its call on leaves nothing to the next one.
    [document, reduced].forEach(told => told.listeners.clear());
    classes.clear();
    frames = new Map();
    const made = { view: on(first), loud: 0, reads: 0, renders: 0 };
    const ctx = app({
        call: { current: () => made.view, takes: () => true, level: () => { made.reads++; return made.loud; } },
        ui: { route, chatId: 'main', contextOpen: false }, dock: { isOpen: false }, render: () => { made.renders++; },
        state: { settings: { avatar: '', name: 'Hatchling' }, tasks: [], goals: [], chats: [{ id: 'main' }], threads: [], browserTasks: [], messages: [] },
        delivery: { connection: { kind: 'ready' } }, approvals: { pending: () => [] },
    });
    const draw = (fields = {}) => {
        made.view = 'kind' in fields ? fields : on({ ...made.view, ...fields });
        made.note = callNote(ctx);
        return made.note;
    };
    draw();
    const part = name => made.note.all.find(node => node.is(name));
    return Object.assign(made, { ctx, draw, part, turn: turns.at(-1), halo: part('call-halo'), state: () => part('call-ring').attributes.get('data-state'), moves: () => made.halo.style.transform ?? 'scale(1.000)' });
}
const RINGS = [
    [{ phase: 'microphone' }, 'asking', false], [{ phase: 'starting' }, 'starting', false], [{ phase: 'getting_ready' }, 'starting', false], [{ phase: 'getting_ready', muted: true }, 'starting', true],
    [{ phase: 'listening' }, 'listening', false], [{ phase: 'listening', muted: true }, 'muted', true],
    [{ phase: 'working' }, 'working', false], [{ phase: 'working', muted: true }, 'working', true],
    [{ phase: 'speaking' }, 'speaking', false], [{ phase: 'speaking', muted: true }, 'speaking', true],
];
test('the ring shows what the call is doing and nothing it isn’t, whatever it showed before', () => {
    const one = call();
    for (const [, before] of RINGS.entries())
        for (const [fields, state, muted] of RINGS) {
            one.draw({ muted: false, ...before[0] });
            one.draw({ muted: false, ...fields });
            const what = `${JSON.stringify(fields)} after ${JSON.stringify(before[0])}`;
            assert.equal(ringOf(on(fields)), state, what);
            assert.equal(one.state(), state, what);
            assert.equal(one.part('call-muted-mark') !== undefined, muted, what);
            assert.equal(one.turn.playState === 'running', state === 'working' || state === 'starting', what);
            assert.equal(frames.size, state === 'listening' || state === 'speaking' || (state === 'starting' && !muted) ? 1 : 0, what);
        }
});
test('what the ring says is written too, and a screen reader is told only that', () => {
    const one = call();
    const words = new Map();
    for (const [fields, state] of RINGS) {
        const note = one.draw({ muted: false, ...fields });
        const status = note.all.find(node => node.attributes.get('role') === 'status');
        const saying = node => node.data ?? node.childNodes.map(saying).join('');
        words.set(state, [...words.get(state) ?? [], saying(status)]);
        for (const name of ['call-halo', 'call-ring-line', 'call-muted-mark'])
            if (one.part(name))
                assert.equal(one.part(name).attributes.get('aria-hidden'), 'true', name);
        assert.ok([...note.all].filter(node => node.tagName === 'button').every(button => button.attributes.get('aria-label')), 'a button that’s only a picture has a name');
    }
    const all = [...words.values()].map(said => new Set(said));
    all.forEach((said, at) => all.slice(at + 1).forEach(other => assert.ok(said.isDisjointFrom?.(other) ?? [...said].every(word => !other.has(word)))));
});
test('as it gets ready the ring fills by how long that took the last time, and is never full before it is', (t) => {
    t.mock.timers.enable({ apis: ['setInterval'] });
    let time = 1000;
    t.mock.method(performance, 'now', () => time);
    for (const isReduced of [false, true]) {
        time = 1000;
        const one = call({ phase: 'microphone' });
        reduced.matches = isReduced;
        const arc = () => one.part('call-ring-done').attributes.get('stroke-dasharray');
        const second = () => { time += 1000; t.mock.timers.tick(1000); };
        one.draw({ phase: 'starting', ready: { since: 1000, usual: 20000 } });
        assert.ok(one.part('call-ring').attributes.has('data-timed'));
        assert.equal(arc(), '0 120');
        assert.equal(one.turn.playState, 'idle', 'it fills, so it doesn’t turn too');
        for (let i = 0; i < 10; i++)
            second();
        assert.equal(arc(), '57 120');
        one.draw({ phase: 'getting_ready' });
        assert.equal(arc(), '57 120', 'a redraw doesn’t set it back');
        for (let i = 0; i < 30; i++)
            second();
        assert.equal(arc(), '114 120', 'longer than the last time');
        one.draw({ phase: 'listening' });
        assert.equal(one.part('call-ring').attributes.has('data-timed'), false);
        one.part('call-ring-done').attributes.set('stroke-dasharray', 'left');
        second();
        assert.equal(arc(), 'left', 'nothing is drawn any more');
        one.draw({ phase: 'getting_ready' });
        const line = one.part('call-ring-done');
        one.draw({ kind: 'over', detail: 'The call is over.', asked: true });
        line.attributes.set('stroke-dasharray', 'left');
        second();
        assert.equal(line.attributes.get('stroke-dasharray'), 'left', 'nor once the call is over');
    }
});
test('while what’s said is held back the ring doesn’t look as if it were heard', () => {
    let why = 'secret';
    const one = call({ phase: 'listening' }, 'chat', ctx => ({ ...ctx, tray: { waits: () => why } }));
    one.loud = 1;
    for (const phase of ['getting_ready', 'listening']) {
        for (why of ['secret', 'telling']) {
            one.draw({ phase });
            pass(20);
            assert.equal(one.moves(), 'scale(1.000)', `${phase}, ${why}`);
        }
        why = undefined;
        one.draw({ phase });
        pass(40);
        assert.equal(one.moves(), 'scale(1.200)', phase);
    }
});
test('where nobody knows how long it takes the ring turns, and shows no part of it as done', () => {
    const one = call({ phase: 'getting_ready', ready: { since: 0, usual: null } });
    assert.equal(one.part('call-ring').attributes.has('data-timed'), false);
    assert.equal(one.part('call-ring-done').attributes.has('stroke-dasharray'), false);
    assert.equal(one.turn.playState, 'running');
    one.draw({ ready: { since: 0, usual: 20000 } });
    assert.equal(one.turn.playState, 'idle');
    one.draw({ kind: 'over', detail: 'The call is over.', asked: true });
});
test('the halo follows the sound: soon up, slower down, no further than it may, and still in silence', () => {
    for (const phase of ['getting_ready', 'listening', 'speaking']) {
        const one = call({ phase });
        pass(20);
        assert.equal(one.halo.style.transform, undefined, 'nothing is heard, so nothing moves');
        one.loud = 1;
        pass(2);
        const [up] = /[\d.]+/u.exec(one.moves());
        assert.ok(up > 1.03 && up < 1.2, one.moves());
        pass(40);
        assert.deepEqual([one.moves(), one.halo.style.opacity], ['scale(1.200)', '0.600']);
        assert.equal(one.part('call-ring-line').style['--heard'], '1.000', 'the line grows too');
        one.loud = 0.5;
        pass(60);
        assert.equal(one.moves(), 'scale(1.100)', 'half as loud, half as far');
        one.loud = 0;
        pass(2);
        assert.ok(Number(/[\d.]+/u.exec(one.moves())[0]) > 1.05);
        pass(80);
        assert.deepEqual([one.moves(), one.halo.style.opacity], ['scale(1.000)', '0.000']);
        assert.equal(one.part('call-ring-line').style['--heard'], '0.000');
        assert.deepEqual(Object.keys(one.halo.style).sort(), ['opacity', 'transform']);
        assert.equal(one.renders, 0, 'the page isn’t redrawn for it');
    }
});
test('while the agent works its step is said as in the chat, with how long it takes, and the ring stands still while it waits', t => {
    // The clock's own timer would keep this file from ending.
    t.mock.method(globalThis, 'setInterval', () => 0);
    let [asks, waits, pending] = [false, null, []];
    const thread = (chatId, state, statusTitle, ago) => ({ id: statusTitle, chatId, state, statusTitle, startedAt: ago === null ? null : new Date(Date.now() - ago).toISOString() });
    const one = call({ phase: 'working' }, 'goals', ctx => Object.assign(ctx, {
        usage: { isAsking: id => asks && id === 'main', askedFor: id => id === 'main' ? 5000 : 0 },
        sideChats: { waitsFor: id => id === 'main' ? waits : null }, approvals: { pending: id => id === waits ? pending : [] },
    }));
    one.ctx.state.chats.push({ id: 'side', title: 'Taxes' });
    const words = node => node.data ?? node.childNodes.map(words).join('');
    const said = name => words(one.part(name)).replace(/\s+/gu, ' ').trim();
    const status = () => words(one.note.all.find(node => node.attributes.get('role') === 'status')).replace(/\s+/gu, ' ').trim();
    const ring = () => [one.turn.playState, one.part('call-ring').attributes.has('data-still')];
    Object.defineProperty(FakeElement.prototype, 'textContent', { configurable: true, set(text) { this.childNodes = [{ data: text }]; } });
    t.after(() => { delete FakeElement.prototype.textContent; });
    assert.equal(said('call-doing'), 'Working on it');
    // Newest first, as they are: what was said last isn't what it's at.
    one.ctx.state.threads.push(thread('main', 'running', 'Working on it', 1000), thread('side', 'running', 'Drawing', 90000), thread('main', 'running', 'Thinking', 17400), thread('main', 'completed', 'Answered', 80000));
    one.draw();
    assert.equal(said('call-doing'), 'Thinking · 12 s', 'the main chat’s, without the time it waited for the owner');
    assert.equal(one.part('turn-elapsed').attributes.get('aria-hidden'), 'true');
    assert.ok(one.part('working-label'));
    assert.equal(status(), 'Working on it. You can keep talking.', 'a screen reader isn’t told each step');
    one.ctx.state.threads[2].startedAt = null;
    one.draw();
    assert.equal(said('call-doing'), 'Thinking');
    assert.deepEqual(ring(), ['running', false]);
    asks = true;
    one.draw();
    assert.equal(status(), 'It waits for your answer, in the main chat. You can keep talking.');
    assert.equal(one.part('call-doing'), undefined);
    assert.deepEqual(ring(), ['idle', true]);
    waits = 'side';
    one.draw();
    assert.equal(status(), 'Waiting for the agent to finish in “Taxes”. You can keep talking.');
    pending = [{ id: 'q' }];
    one.draw({ muted: true });
    assert.equal(status(), 'The agent asks you something in “Taxes”. Your message goes once it’s done there. You’re muted.');
    assert.deepEqual(ring(), ['idle', true]);
    one.draw({ phase: 'listening', muted: false });
    assert.equal(one.part('call-doing') ?? one.part('call-held'), undefined);
    assert.equal(ring()[1], false);
    [asks, waits] = [false, null];
    one.draw({ phase: 'working' });
    assert.deepEqual(ring(), ['running', false]);
});
test('the comet’s dots grow smaller and fainter behind its head, on the ring', () => {
    const dots = call({ phase: 'working' }).part('call-ring-comet').all.filter(node => node.attributes.has('cx')).map(node => ['cx', 'cy', 'r', 'opacity'].map(name => Number(node.attributes.get(name))));
    assert.equal(dots.length, 14);
    assert.deepEqual(dots[0], [60, 3.5, 5.5, 1]);
    assert.ok(dots[1][0] < 60, 'the tail is behind a head that goes clockwise');
    dots.forEach(([x, y, r, opacity], at) => {
        assert.ok(Math.abs(Math.hypot(x - 60, y - 60) - 56.5) < 0.02);
        assert.ok(at === 0 || (r < dots[at - 1][2] && opacity < dots[at - 1][3]));
    });
});
test('a redraw keeps the ring’s own elements and where they are, so nothing starts again', () => {
    const one = call({ phase: 'working' });
    const line = one.part('call-ring-line');
    for (let i = 0; i < 5; i++)
        one.draw();
    assert.equal(one.part('call-ring-line'), line);
    assert.equal(one.turn.plays, 1);
    assert.deepEqual(one.turn.frames, [{ transform: 'rotate(0deg)' }, { transform: 'rotate(360deg)' }]);
    assert.equal(turns.at(-1), one.turn);
    one.draw({ phase: 'speaking' });
    one.loud = 1;
    pass(40);
    one.draw({ unsent: 'words' });
    assert.equal(one.part('call-halo'), one.halo);
    assert.equal(one.moves(), 'scale(1.200)');
    assert.equal(frames.size, 1);
});
test('nothing is measured or moves once the call ends, out of sight, off the page or with less motion', () => {
    const still = {
        ended: one => one.draw({ kind: 'over', detail: 'The call is over.', asked: true }),
        gone: one => one.draw({ kind: 'none' }),
        muted: one => one.draw({ phase: 'listening', muted: true }),
        hidden: () => { document.hidden = true; document.tell(); },
        'less motion': () => { reduced.matches = true; reduced.tell(); },
        'off the page': one => { one.halo.isConnected = false; pass(1); },
    };
    for (const [why, stop] of Object.entries(still)) {
        const one = call({ phase: 'speaking' });
        one.loud = 1;
        pass(20);
        assert.ok(one.reads > 0);
        stop(one);
        const { reads } = one;
        pass(20);
        assert.equal(one.reads, reads, why);
        assert.equal(frames.size, 0, why);
        assert.deepEqual([one.moves(), one.halo.style.opacity], ['scale(1.000)', '0.000'], why);
    }
    for (const [why, stop] of Object.entries(still).filter(([why]) => why !== 'off the page')) {
        const one = call({ phase: 'working' });
        assert.equal(one.turn.playState, 'running');
        stop(one);
        assert.equal(one.turn.playState, 'idle', why);
    }
});
test('seen again, or with motion wanted again, it goes on; and an ended call listens to nothing', () => {
    const one = call({ phase: 'speaking' });
    document.hidden = true;
    document.tell();
    one.draw();
    assert.equal(frames.size, 0, 'nor does a redraw start it out of sight');
    document.hidden = false;
    document.tell();
    assert.equal(frames.size, 1);
    reduced.matches = true;
    reduced.tell();
    one.draw({ phase: 'working' });
    assert.deepEqual([one.state(), one.turn.playState, frames.size], ['working', 'idle', 0], 'the ring still changes');
    reduced.matches = false;
    reduced.tell();
    assert.equal(one.turn.playState, 'running');
    const before = document.listeners.size;
    one.draw({ kind: 'none' });
    assert.equal(document.listeners.size, before - 1);
    assert.equal(call().halo === one.halo, false, 'the next call has its own');
});
test('the app that goes away takes the ring’s frames and listeners with it', () => {
    // Everything else of an app's, for its own `dispose` to put away.
    const rest = new Proxy(function () { }, { get: () => rest, apply: () => rest });
    globalThis.window = rest;
    for (const phase of ['speaking', 'working']) {
        let leaving = false;
        const one = call({ phase }, 'chat', ctx => new Proxy(ctx, { get: (known, name) => ['call', 'ui', 'state', 'dock', 'delivery', 'approvals'].includes(name) && !leaving ? known[name] : rest }));
        one.loud = 1;
        pass(5);
        assert.deepEqual([document.listeners.size, reduced.listeners.size], [1, 1]);
        leaving = true;
        App.prototype.dispose.call(one.ctx);
        assert.equal(one.halo.isConnected, true, 'the page may be left as it was');
        const { reads } = one;
        pass(20);
        assert.deepEqual([one.reads, frames.size, one.turn.playState, document.listeners.size, reduced.listeners.size], [reads, 0, 'idle', 0, 0]);
    }
    delete globalThis.window;
});
test('muted while it speaks, it says so, and not that it will listen again', () => {
    const one = call();
    const said = fields => one.draw(fields).all.find(node => node.attributes.get('role') === 'status').childNodes[0].data;
    assert.equal(said({ phase: 'speaking', muted: true }), 'Speaking. You’re muted.');
    assert.equal(said({ phase: 'speaking', muted: false }), 'Speaking. It isn’t listening until it’s done.');
});
test('the picture opens the agent’s panel where the small round one does, and elsewhere is only a picture', () => {
    const one = call();
    const picture = () => one.draw().all.find(node => node.is('floating-agent-toggle') || node.is('call-portrait'));
    assert.deepEqual([picture().tagName, picture().attributes.get('id'), picture().attributes.get('aria-label')], ['button', 'call-picture', 'Show agent status']);
    one.ctx.ui.contextOpen = true;
    assert.equal(picture().tagName, 'img', 'its panel is open');
    one.ctx.ui.contextOpen = false;
    one.ctx.dock.isOpen = true;
    assert.equal(picture().tagName, 'img', 'a document is open');
    one.ctx.dock.isOpen = false;
    one.ctx.ui.route = 'goals';
    assert.equal(picture().tagName, 'img');
    assert.equal(picture().attributes.get('alt'), '', 'the words beside it say it all');
    one.ctx.ui.route = 'search';
    assert.equal(picture().tagName, 'button');
});
test('the buttons keep one order, and each its own place', () => {
    const one = call();
    const buttons = fields => one.draw(fields).all.filter(node => node.is('call-control')).map(node => node.attributes.get('id'));
    assert.deepEqual(buttons({ phase: 'microphone' }), ['call-end']);
    assert.deepEqual(buttons({ phase: 'listening' }), ['call-mute', 'call-end']);
    assert.deepEqual(buttons({ phase: 'speaking' }), ['call-mute', 'call-hush', 'call-end']);
    const css = readFileSync('src/styles/call.css', 'utf8');
    assert.match(css, /#call-hush \{ grid-area: 1 \/ 2; \}/u);
    assert.match(css, /#call-end \{ grid-area: 1 \/ 3;/u);
});
test('the Call button is where the call then shows: at the chat’s top right in a wide window, in a phone’s composer', () => {
    const one = call();
    one.draw({ kind: 'none' });
    for (const [width, place] of [[1280, 'top'], [801, 'top'], [800, 'composer'], [390, 'composer']]) {
        globalThis.innerWidth = width;
        for (const where of ['top', 'composer'])
            assert.equal(callButton(one.ctx, where) !== null, where === place, `${where} at ${width}`);
    }
    globalThis.innerWidth = 1280;
    one.draw({ kind: 'on' });
    assert.equal(callButton(one.ctx, 'top'), null, 'one is on');
});
test('the card is where a wide window has room for it beside the words, and a phone has the picture on top', () => {
    const forms = [
        [1280, 800, 960, true, 'card'], [1280, 800, 600, true, 'card'], [1280, 800, 540, false, 'card'], [1280, 800, 539, true, 'top'], [1280, 800, 539, false, 'row'],
        [820, 1100, 751, true, 'card'], [801, 390, 732, true, 'card'], [800, 1100, 731, true, 'top'], [800, 1100, 731, false, 'row'],
        [390, 844, 334, true, 'top'], [390, 844, 334, false, 'row'], [667, 375, 611, true, 'row'], [390, 500, 334, true, 'row'], [390, 501, 334, true, 'top'],
    ];
    for (const [width, height, room, isChat, form] of forms)
        assert.equal(callForm({ width, height, room, isChat }), form, `${width} by ${height}, ${room} for ${isChat ? 'the chat' : 'a page'}`);
});
const css = readFileSync('src/styles/call.css', 'utf8').replace(/\/\*[\s\S]*?\*\//gu, '');
const rules = [...css.matchAll(/([^{}]+)\{([^{}]*)\}/gu)].map(([, selector, body]) => [selector.trim(), body.trim()]);
test('each ring has a shape of its own, so its colour never says it alone', () => {
    const shape = state => rules.filter(([selector, body]) => selector.includes(`[data-state='${state}'] > .call-ring-line`) && !body.startsWith('color')).map(rule => rule.join()).join('\n').replaceAll(state, '');
    const shapes = ['asking', 'starting', 'listening', 'working', 'speaking', 'muted'].map(shape);
    assert.equal(new Set(shapes).size, shapes.length, shapes.join('\n--\n'));
    const waits = Object.fromEntries(rules).valueOf()['[data-still] > .call-ring-line'];
    assert.match(waits, /stroke-dasharray: 48 12/u, 'nor does work that waits look like work');
    assert.ok(rules.some(([selector]) => selector === "[data-state='working']:not([data-still]) > .call-ring-line > .call-ring-comet"));
    assert.doesNotMatch(css, /animation|transition|@keyframes/u, 'what moves is the script’s, which stops it');
});
const sheets = ['tokens', 'surfaces'].map(name => readFileSync(`src/styles/${name}.css`, 'utf8').split(":root[data-theme='light']"));
const tokens = part => Object.fromEntries(sheets.flatMap(sheet => [...(sheet[part] ?? '').split('@media')[0].matchAll(/--([a-z-]+):\s*(#[a-f0-9]{6});/gu)].map(([, name, value]) => [name, value])));
const dark = tokens(0), light = { ...dark, ...tokens(1) };
const luminance = hex => hex.slice(1).match(/../g).map(part => parseInt(part, 16) / 255).map(value => value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4).reduce((sum, value, at) => sum + value * [0.2126, 0.7152, 0.0722][at], 0);
const contrast = (one, other) => { const [low, high] = [luminance(one), luminance(other)].sort((a, b) => a - b); return (high + 0.05) / (low + 0.05); };
/** What `selector`'s last rule in call.css gives `property`, as a token's name. */
const painted = (selector, property) => rules.filter(([names]) => names.split(',').some(name => name.trim() === selector)).map(([, body]) => new RegExp(`(?:^|[;\\s])${property}:[^;]*var\\(--([a-z-]+)\\)`, 'u').exec(body)?.[1]).filter(Boolean).at(-1);
test('ring and buttons stand out 3 to 1 and words 4.5 to 1 from what they’re on, in both themes', () => {
    const ring = ['.call-ring', ...['listening', 'working', 'speaking'].map(state => `.call-ring[data-state='${state}']`)].map(selector => painted(selector, 'color'));
    assert.deepEqual(ring, ['muted', 'accent', 'attention', 'success']);
    const pairs = [
        ...['surface', 'bg'].flatMap(under => [
            ...ring.map(colour => [colour, under, 3]),
            [painted('.call-control.icon-button', 'border'), under, 3], [painted('.call-control.icon-button', 'color'), under, 3], [painted('#call-end', 'background'), under, 3], [painted('.call-control.is-muted', 'background'), under, 3],
            [painted('.call-on', 'color'), under, 4.5], [painted('.call-unsent', 'color'), under, 4.5],
        ]),
        [painted('#call-end', 'color'), painted('#call-end', 'background'), 3], [painted('.call-control.is-muted', 'color'), painted('.call-control.is-muted', 'background'), 3], [painted('.call-muted-mark', 'color'), painted('.call-muted-mark', 'background'), 3],
        [painted('.call-control.icon-button', 'color'), painted('.call-control.icon-button:hover', 'background'), 3],
    ];
    for (const [mode, palette] of [['dark', dark], ['light', light]])
        for (const [one, other, least] of pairs) {
            assert.ok(palette[one] && palette[other], `${one} on ${other}`);
            assert.ok(contrast(palette[one], palette[other]) >= least, `${mode}: ${one} on ${other} is ${contrast(palette[one], palette[other]).toFixed(2)}`);
        }
});
test('every button of a call is at least 44 pixels', () => {
    assert.equal(/--control-touch:\s*(\d+)px/u.exec(readFileSync('src/styles/tokens.css', 'utf8'))?.[1], '44');
    const [, body] = rules.find(([selector]) => selector === '.call-control.icon-button');
    assert.match(body, /width: var\(--control-touch\); height: var\(--control-touch\);/u);
    assert.match(css, /pointer: coarse\) \{ \.conversation-toolbar > \.call-button \{ width: var\(--control-touch\); height: var\(--control-touch\);/u);
});
