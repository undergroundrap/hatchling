// What moves as a page is drawn anew (#612): by a row's name, not its element, so that a redraw
// never starts a motion over; and nothing for an unchanged page or for less motion.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
let now = 1000;
Object.defineProperty(globalThis, 'performance', { value: { now: () => now } });
const switched = [];
const reduced = { matches: false, addEventListener: (kind, act) => { assert.equal(kind, 'change'); switched.push(act); } };
globalThis.matchMedia = () => reduced;
globalThis.document = { hidden: false };
globalThis.innerHeight = 800;
class CSSAnimation {
}
/** What was read and moved, in order. */
let order = [];
let knowsSprings = true;
Object.assign(globalThis, { CSSAnimation, CSS: { supports: (name, value) => name === 'transition-timing-function' && value.startsWith('linear(') && knowsSprings }, getComputedStyle: (element, part) => (part === '::before' ? { transform: element.slid ?? 0 } : { opacity: String(element.opacity ?? 1) }), DOMMatrixReadOnly: class {
        constructor(m42) { this.m42 = m42; }
    } });
const { leave, PageMotion } = await import('../../dist/app/app/page-motion.js');
class El {
    made = [];
    offsetWidth = 44;
    offsetHeight = 44;
    constructor(dataset = {}, top = 0, left = 0, user = false, height = 40) {
        Object.assign(this, { dataset, top, left, height, classList: { contains: name => name === 'user' && user } });
    }
    getBoundingClientRect() { order.push('read'); return { top: this.top, left: this.left, bottom: this.top + this.height }; }
    /** A waiting card's dock ends at 550. */
    closest(sought) { assert.equal(sought, '.task-approval-dock'); return (this.dataset.motion ?? '').startsWith('ask-') ? new El({}, 510) : null; }
    animate(frames, options) {
        order.push('move');
        const animation = { frames, options, currentTime: 0, stopped: false, cancel() { this.stopped = true; } };
        this.made.push(animation);
        return animation;
    }
}
/** A page of rows and messages, each [name, top], [name, top, left] or [name, top, left, height]. */
function drawn({ page = 'goals ', rows = [], messages = [], later = false, chat, mark = 100, turning = [] }) {
    const main = new El({ scroll: page });
    main.lastElementChild = new El();
    return { main, body: main.lastElementChild, mark: new El({}, mark), rows: rows.map(([name, top, left, height]) => new El({ motion: name }, top, left, false, height)), messages: messages.map(([name, user = false]) => new El(name.startsWith('out') ? { outboxId: name } : { messageId: name }, 0, 0, user)), chat: chat === undefined ? null : new El({ chatId: chat }), later: later ? new El() : null, turning };
}
function app(first) {
    let at = first;
    const root = {
        querySelector: what => ({ '.main-region': at?.main, '.rail-primary > .active': at?.mark, '.conversation-toolbar': at?.chat, '#chat-later': at?.later })[what] ?? null,
        querySelectorAll: what => (what === '.message-row' ? at?.messages : at?.rows) ?? [],
        getAnimations: () => at.turning,
    };
    const motion = new PageMotion(root);
    return next => { const seen = motion.look(); at = drawn(next); motion.move(seen); return at; };
}
const moved = page => [page.body, page.mark, ...page.rows, ...page.messages].flatMap(each => each.made);
const start = overrides => { now += 5000; reduced.matches = false; document.hidden = false; return app(drawn({ ...overrides })); };
test('the first page, and one drawn again as it was, are just there', () => {
    now += 5000;
    assert.deepEqual(moved(app(undefined)({ rows: [['a', 10]] })), []);
    assert.deepEqual(moved(start({ rows: [['a', 10], ['b', 60]] })({ rows: [['a', 10], ['b', 60.4]] })), []);
});
test('another page comes into view, and its rows in sight one after the other', () => {
    const page = start({ rows: [['x', 10]] })({ page: 'ideas ', rows: Array.from({ length: 12 }, (_, at) => [`i${at}`, at * 90]) });
    assert.deepEqual(page.body.made[0].frames, [{ opacity: 0 }, { opacity: 1 }], 'its words stay where they are');
    assert.deepEqual(page.rows.map(row => row.made[0]?.options.delay), [0, 26, 52, 78, 104, 130, 156, 182, 182, undefined, undefined, undefined]);
    assert.ok(page.rows.slice(0, 9).every(row => row.made[0].options.fill === 'backwards'), 'one that waits its turn isn’t seen before it');
});
test('a list of its own on the same page is another page', () => {
    const page = start({ page: 'memory all', rows: [['a', 10]] })({ page: 'memory logs', rows: [['a', 400]] });
    assert.deepEqual(page.rows[0].made[0].frames[0], { opacity: 0, transform: 'translateY(10px)' });
});
test('a waiting card that grows or shrinks upwards keeps its answers where they are', () => {
    const next = start({ rows: [['ask-a', 300, 0, 200]] });
    assert.deepEqual(moved(next({ rows: [['ask-a', 257, 0, 243]] })), []);
    assert.deepEqual(moved(next({ rows: [['ask-a', 300, 0, 200]] })), []);
    assert.deepEqual(next({ rows: [['ask-a', 270, 0, 200]] }).rows[0].made[0].frames, [{ transform: 'translate(0px, 30px)' }, { transform: 'none' }], 'its foot moves');
    // More of it than there's room for: its answers are at the dock's foot, whatever is below that.
    const long = start({ rows: [['ask-a', 150, 0, 500]] });
    assert.deepEqual(moved(long({ rows: [['ask-a', 193, 0, 500]] })), []);
    assert.deepEqual(moved(long({ rows: [['ask-a', 193, 0, 900]] })), []);
});
test('when a row goes the others glide to their places, both ways', () => {
    const page = start({ rows: [['a', 10], ['b', 60], ['c', 60, 300]] })({ rows: [['b', 10], ['c', 10, 0]] });
    assert.deepEqual(page.rows.map(row => row.made[0].frames[0].transform), ['translate(0px, 50px)', 'translate(300px, 50px)']);
});
test('a row that comes settles in, and none far out of sight moves', () => {
    const page = start({ rows: [['a', 10], ['far', 3000], ['near', 3000]] })({ rows: [['new', 10], ['a', 60], ['far', 3050], ['near', 100], ['below', 3000]] });
    assert.deepEqual(page.rows.map(row => row.made.length), [1, 1, 0, 0, 0]);
    assert.equal(page.rows[0].made[0].frames[0].opacity, 0);
});
test('a motion goes on where it was through a redraw, and ends when it ends', () => {
    const redraw = start({ rows: [['a', 10], ['b', 60]] });
    const next = { rows: [['b', 10]] };
    redraw(next);
    now += 100;
    const under = redraw(next);
    assert.equal(under.rows[0].made.length, 1);
    assert.equal(under.rows[0].made[0].currentTime, 100);
    assert.equal(under.rows[0].made[0].frames[0].transform, 'translate(0px, 50px)');
    now += 400;
    assert.deepEqual(moved(redraw(next)), []);
});
test('a row whose place changes on the way starts from where it is by then', () => {
    const redraw = start({ rows: [['a', 10], ['b', 60], ['c', 110]] });
    const under = redraw({ rows: [['b', 10], ['c', 60]] });
    now += 100;
    under.rows[1].top = 85; // halfway there
    const last = redraw({ rows: [['c', 10]] }).rows[0].made[0];
    assert.deepEqual([last.frames, last.currentTime], [[{ transform: 'translate(0px, 75px)' }, { transform: 'none' }], 0]);
});
test('one that’s still coming in when its place changes glides there as seen as it was', () => {
    const redraw = start({});
    const page = redraw({ page: 'ideas ', rows: [['i', 10], ['j', 110], ['k', 210]] });
    now += 120;
    Object.assign(page.rows[1], { opacity: .4, top: 114 });
    const next = redraw({ page: 'ideas ', rows: [['j', 10], ['k', 110]] });
    assert.deepEqual(next.rows[0].made[0].frames, [{ opacity: .4, transform: 'translate(0px, 104px)' }, { opacity: 1, transform: 'none' }]);
});
test('one that waits its turn has its whole time, and the page goes on coming in', () => {
    const redraw = start({});
    const ideas = { page: 'ideas ', rows: Array.from({ length: 8 }, (_, at) => [`i${at}`, at * 90]) };
    redraw(ideas);
    now += 170;
    assert.equal(redraw(ideas).body.made[0].currentTime, 170);
    now += 200; // 370: past 300, not past the last one's 182 + 300
    const page = redraw(ideas);
    assert.deepEqual([page.body.made.length, page.rows[0].made.length, page.rows[7].made[0].currentTime], [0, 0, 370]);
});
test('every place is read before anything is moved', () => {
    const redraw = start({ rows: [['a', 10], ['b', 60], ['c', 110]] });
    order = [];
    redraw({ rows: [['b', 10], ['c', 60], ['d', 110]] });
    assert.ok(order.lastIndexOf('read') < order.indexOf('move'), order.join(' '));
});
test('a page left while it came in takes its motions with it', () => {
    const redraw = start({});
    redraw({ page: 'ideas ', rows: [['i', 10]] });
    now += 20;
    const back = redraw({ page: 'goals ', rows: [['g', 10]] });
    assert.equal(back.body.made[0].currentTime, 0);
    now += 20;
    assert.deepEqual(redraw({ page: 'goals ', rows: [['g', 10], ['i', 60]] }).rows.map(row => row.made[0].currentTime), [20, 0]);
});
test('a new message at the end rises; older ones, another chat’s and one that was sent don’t', () => {
    const chat = (messages, id = 'main') => ({ page: 'chat ', chat: id, messages });
    const counts = page => page.messages.map(row => row.made.length);
    assert.deepEqual(counts(start(chat([['m1'], ['m2']]))(chat([['m0'], ['m1'], ['m2'], ['out-1', true]]))), [0, 0, 0, 1]);
    assert.deepEqual(counts(start(chat([['m1'], ['out-1', true]]))(chat([['m1'], ['m2', true], ['m3']]))), [0, 0, 1], 'sent, it was there already');
    assert.deepEqual(counts(start(chat([['m1']]))(chat([['n1'], ['n2']], 'side'))), [0, 0]);
    assert.deepEqual(counts(start(chat([]))(chat([['m1'], ['m2']]))), [0, 0], 'a chat that was read in');
    assert.deepEqual(counts(start(chat([['m1']]))(chat([['n1'], ['n2']]))), [0, 0], 'none it knew');
    assert.deepEqual(counts(start({ ...chat([['m1']]), later: true })(chat([['m1'], ['m2'], ['m3']]))), [0, 0, 0], 'said long ago, and drawn as the owner goes down');
});
test('a message goes on rising through a redraw, and through its being sent', () => {
    const chat = messages => ({ page: 'chat ', messages });
    const redraw = start(chat([['m1']]));
    const rise = redraw(chat([['m1'], ['out-1', true]])).messages[1].made[0];
    assert.equal(rise.frames[0].transform, 'translateY(18px) scale(.97)');
    now += 60;
    assert.equal(redraw(chat([['m1'], ['out-1', true]])).messages[1].made[0].currentTime, 60);
    now += 60;
    const sent = redraw(chat([['m1'], ['m2', true]])).messages[1].made[0];
    assert.deepEqual([sent.currentTime, sent.frames], [120, rise.frames]);
    now += 400;
    assert.deepEqual(moved(redraw(chat([['m1'], ['m2', true]]))), []);
});
test('what goes from under an answer as yours is sent doesn’t take its rise', () => {
    const redraw = start({ page: 'chat ', messages: [['m1'], ['m1:going']] });
    redraw({ page: 'chat ', messages: [['m1'], ['m1:going'], ['out-1', true]] });
    now += 74;
    assert.equal(redraw({ page: 'chat ', messages: [['m1'], ['m2', true]] }).messages[1].made[0].currentTime, 74);
});
test('an answer that comes above one of yours that still waits rises, and yours doesn’t anew', () => {
    const redraw = start({ page: 'chat ', messages: [['m1'], ['out-1', true]] });
    const page = redraw({ page: 'chat ', messages: [['m1'], ['m2'], ['out-1', true]] });
    assert.deepEqual(page.messages.map(row => row.made.map(each => each.frames[0].transform)), [[], ['translateY(8px)'], []]);
});
test('a long chat costs what it holds, not its square', () => {
    let read = 0;
    const counted = page => {
        for (const row of page.messages) {
            const { messageId } = row.dataset;
            Object.defineProperty(row.dataset, 'messageId', { get: () => { read++; return messageId; } });
        }
        return page;
    };
    const all = Array.from({ length: 2000 }, (_, at) => [`m${at}`]);
    let at = counted(drawn({ page: 'chat ', chat: 'main', messages: all }));
    now += 5000;
    const motion = new PageMotion({ querySelector: what => ({ '.main-region': at.main, '.conversation-toolbar': at.chat })[what] ?? null, querySelectorAll: what => what === '.message-row' ? at.messages : at.rows, getAnimations: () => [] });
    const seen = motion.look();
    at = counted(drawn({ page: 'chat ', chat: 'main', messages: [...all, ['new']] }));
    motion.move(seen);
    assert.equal(at.messages.at(-1).made.length, 1);
    assert.ok(read < 3 * 2001, `${read} names read`);
});
test('the mark slides from the last page’s name to this one’s, and not for a nudge', () => {
    const redraw = start({ mark: 100 });
    const page = redraw({ page: 'ideas ', mark: 212 });
    assert.deepEqual([page.mark.made[0].frames[0].transform, page.mark.made[0].options.pseudoElement], ['translate(0px, -112px)', '::before']);
    now += 90;
    assert.equal(redraw({ page: 'ideas ', mark: 212 }).mark.made[0].currentTime, 90);
    // On to a third while it slides: from where the mark is by then, not from the second's place.
    const third = start({ mark: 100 });
    third({ page: 'ideas ', mark: 212 }).mark.slid = -50;
    now += 90;
    assert.equal(third({ page: 'memory ', mark: 324 }).mark.made[0].frames[0].transform, 'translate(0px, -162px)');
    // Close to there already, it still doesn't jump.
    const near = start({ mark: 100 });
    near({ page: 'ideas ', mark: 212 }).mark.slid = -12;
    now += 90;
    assert.equal(near({ page: 'memory ', mark: 210 }).mark.made[0].frames[0].transform, 'translate(0px, -10px)');
    assert.equal(start({ mark: 100 })({ mark: 104 }).mark.made.length, 0);
});
test('less motion, and a window out of sight, move nothing, nor later', () => {
    for (const still of [() => { reduced.matches = true; }, () => { document.hidden = true; }]) {
        const redraw = start({ rows: [['a', 10], ['b', 60]] });
        redraw({ rows: [['b', 10]] });
        still();
        assert.deepEqual(moved(redraw({ rows: [['b', 10], ['c', 60]] })), []);
        reduced.matches = document.hidden = false;
        assert.deepEqual(moved(redraw({ rows: [['b', 10], ['c', 60]] })), []);
    }
});
test('less motion switched on stops what moves at once', () => {
    const redraw = start({ rows: [['a', 10], ['b', 60]] });
    const page = redraw({ page: 'ideas ', mark: 212, rows: [['i', 10]] });
    switched.at(-1)();
    assert.ok(moved(page).every(each => !each.stopped), 'switched off again');
    reduced.matches = true;
    switched.at(-1)();
    assert.deepEqual(moved(page).map(each => each.stopped), [true, true, true]);
    reduced.matches = false;
    assert.deepEqual(moved(redraw({ page: 'ideas ', mark: 212, rows: [['i', 10]] })), []);
});
test('a browser that knows no such spring still draws the page', () => {
    now += 5000;
    let at = drawn({ mark: 100 });
    knowsSprings = false;
    const motion = new PageMotion({ querySelector: what => ({ '.main-region': at.main, '.rail-primary > .active': at.mark })[what] ?? null, querySelectorAll: () => [], getAnimations: () => [] });
    knowsSprings = true;
    const seen = motion.look();
    at = drawn({ page: 'ideas ', mark: 212 });
    motion.move(seen);
    assert.equal(at.mark.made[0].options.easing, 'cubic-bezier(.2, .8, .2, 1)');
});
test('what turns without end goes by one clock, and what ends is left alone', () => {
    const turning = [Infinity, 1].map(iterations => Object.assign(new CSSAnimation(), { startTime: 77, effect: { getTiming: () => ({ iterations }) } }));
    start({})({ turning });
    assert.deepEqual(turning.map(each => each.startTime), [0, 77]);
});
test('a notice lifts off and can’t be used meanwhile; for less motion it’s gone at once', async () => {
    const notice = () => Object.assign(new El(), { gone: 0, remove() { this.gone++; }, animate(...asked) { this.made.push(asked); return { finished: Promise.resolve() }; } });
    reduced.matches = false;
    const one = notice();
    leave(one);
    leave(one);
    assert.deepEqual([one.inert, one.gone, one.made.length, one.made[0][1].fill], [true, 0, 1, 'forwards'], 'its time ran out as it left');
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(one.gone, 1);
    reduced.matches = true;
    const other = notice();
    leave(other);
    assert.deepEqual([other.inert, other.gone], [undefined, 1]);
    reduced.matches = false;
    document.hidden = true;
    const unseen = notice();
    leave(unseen);
    document.hidden = false;
    assert.deepEqual([unseen.inert, unseen.gone], [undefined, 1]);
});
test('the spring is one, here and in the styles', () => {
    const spring = /--motion-spring: ([^;]+);/.exec(readFileSync('src/styles/tokens.css', 'utf8'))[1];
    assert.equal(/const SPRING_CURVE = '([^']+)'/.exec(readFileSync('src/app/page-motion.ts', 'utf8'))[1], spring);
});
