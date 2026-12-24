// A script on a schedule as its owner sees it (WO-079): whole on its card,
// whole again in Schedules, and why it can't be shown when it can't. Over a
// minimal DOM.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
class FakeNode {
    childNodes = [];
    append(...nodes) { this.childNodes.push(...nodes.map(node => typeof node === 'string' ? new FakeText(node) : node)); }
    prepend(...nodes) { this.childNodes.unshift(...nodes); }
    replaceChildren(...nodes) { this.childNodes = []; this.append(...nodes); }
}
class FakeText extends FakeNode {
    constructor(data) { super(); this.data = data; }
}
class FakeElement extends FakeNode {
    attributes = new Map();
    listeners = new Map();
    dataset = {};
    style = {};
    classList = { add() { }, remove() { }, toggle() { }, contains: () => false };
    constructor(tag) { super(); this.tagName = tag; }
    setAttribute(name, value) { this.attributes.set(name, String(value)); }
    getAttribute(name) { return this.attributes.get(name) ?? null; }
    addEventListener(name, handler) { this.listeners.set(name, handler); }
    querySelector() { return null; }
    set textContent(value) { this.childNodes = [new FakeText(value)]; }
}
globalThis.Node = FakeNode;
globalThis.requestAnimationFrame = () => 0;
globalThis.document = { createElement: tag => new FakeElement(tag), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data), createDocumentFragment: () => new FakeElement('fragment'), getElementById: () => null, querySelectorAll: () => [], activeElement: null, body: null };
const { otherLetters, programLines, reviewFields } = await import('../../dist/app/features/approvals/fields.js');
const { renderSchedule } = await import('../../dist/app/features/schedule/schedule.js');
const { openJobDetail } = await import('../../dist/app/features/context/schedules.js');
const text = node => node instanceof FakeText ? node.data : node.childNodes.map(text).join('');
function findAll(node, predicate, out = []) {
    if (node instanceof FakeElement && predicate(node))
        out.push(node);
    for (const child of node.childNodes)
        findAll(child, predicate, out);
    return out;
}
const named = (node, label) => findAll(node, element => element.tagName === 'button' && text(element) === label)[0];
const flush = () => new Promise(resolve => setImmediate(resolve));
const code = node => findAll(node, element => element.tagName === 'code').map(text);
const lines = node => findAll(node, element => element.tagName === 'li').map(text);
const JOB = { id: 'sch-1', title: 'Rain check', kind: 'time', schedule: 'Every day at 08:00', recurring: true, limit: 'Runs a script you approved', source: '', event: '', goalId: null, health: 'ok', lastRun: '', nextRun: 'Wed 08:00' };
/** An app with one schedule, whose broker says `script` of it and reads it back as `shown`. */
function app(script, shown, asked = []) {
    const opened = [], said = [];
    const attention = { items: () => [], listed: () => 'read', script: id => id === JOB.id ? script : undefined, readScript: id => { asked.push(id); return Promise.resolve(shown); } };
    return {
        opened, said, attention,
        delivery: { connection: { kind: 'ready', detail: '' } }, state: { mode: 'live', goals: [], jobs: [JOB] },
        ui: { scheduleFilter: 'all' },
        contentLoading: { read: () => ({ phase: 'ready', visible: false }) },
        dialogs: { open: (title, body) => { opened.push({ title, body }); return { title, body, close() { } }; }, confirm() { } },
        navigate() { }, render() { }, toast: (...words) => said.push(words),
    };
}
test('a program on a card is every line of it, numbered, and what is hidden in it is shown', () => {
    const program = 'import json\n\n# <b>x</b> [Approve](https://x.example)\n\tprint(1)\n';
    const card = reviewFields([{ label: 'The script, all of it: 4 lines', value: program, source: 'agent', code: true }, { label: 'When', value: 'line one\nline two', source: 'broker' }]);
    assert.deepEqual(lines(card), ['import json', '', '# <b>x</b> [Approve](https://x.example)', '\tprint(1)']);
    const [list] = findAll(card, element => element.tagName === 'ol');
    assert.equal(list.getAttribute('aria-label'), 'The script, all of it: 4 lines');
    // Nothing folds it away or holds part of it back.
    assert.equal(findAll(card, element => ['details', 'button', 'summary'].includes(element.tagName)).length, 0);
    assert.match(text(card), /line one\nline two/u, 'a field that is no program is shown as before');
    assert.deepEqual(lines(programLines(`a${String.fromCodePoint(0x202e)}b`, 'x')), ['a⟨U+202E⟩b']);
    assert.deepEqual(lines(programLines('a\n\n', 'x')), ['a', ''], 'only the end of the last line is no line');
    const long = Array.from({ length: 1000 }, (_, at) => `print(${at})`);
    assert.deepEqual(lines(programLines(long.join('\n'), 'x')), long, 'a long one is cut');
});
test('each letter of a program that may be taken for a plain one is boxed, in words too (WO-079)', () => {
    const boxes = node => findAll(node, element => element.tagName === 'mark');
    const said = node => findAll(node, element => element.getAttribute('class') === 'sr-only').map(text);
    const page = programLines('t\u043Etal = 1\nprint("\u043F\u0440\u0438", "\u05D0", "\u00FCber", "\u5B9F")\npa\u0261e(l\u0131)\n', 'x');
    assert.deepEqual(said(page), ['Not a plain letter, U+043E: ', '3 letters that aren’t plain: ', 'Not a plain letter, U+05D0: ', 'Not a plain letter, U+0261: ', 'Not a plain letter, U+0131: ']);
    assert.equal(boxes(page)[1].getAttribute('title'), 'Not plain letters: U+043F U+0440 U+0438');
    assert.deepEqual(lines(page)[0], 'tNot a plain letter, U+043E: \u043Etal = 1', 'the rest of its line is lost');
    assert.match(text(page), /^A letter in a box isn’t a plain one\./u);
    const plain = programLines('print("\u00FCber 20\u2103")\n', 'x');
    assert.deepEqual([boxes(plain).length, text(plain)], [0, 'print("\u00FCber 20\u2103")'], 'it says there are boxes, and there are none');
    // An East Asian one is boxed beside plain letters or digits, and by itself it isn't.
    const mixed = programLines('print("2026\u5E74", "\u5B9F")\n', 'x');
    assert.deepEqual(boxes(mixed).map(box => [box.getAttribute('title'), text(box).at(-1)]), [['Not plain letters: U+5E74', '\u5E74']]);
    // On the card and read back, it's the same list, which the page lays out left to right.
    for (const shown of [reviewFields([{ label: 'x', value: '\u043E', source: 'agent', code: true }]), page])
        assert.equal(findAll(shown, element => element.getAttribute('class') === 'program-lines' && element.getAttribute('dir') === 'ltr').length, 1);
});
test('the app boxes the letters that the broker counts, and no others (WO-079)', () => {
    const source = readFileSync('../crates/hatchling-broker/src/approved_script.rs', 'utf8');
    const ranges = name => {
        const body = source.slice(source.indexOf(`fn ${name}(c: char)`)).split('\n}\n')[0];
        const counted = name === 'look_alike' ? body.slice(body.indexOf("'\\u{B7}'"), body.indexOf('=> true')) : body;
        return [...counted.matchAll(/'\\u\{([0-9A-F]+)\}'(?:\.\.='\\u\{([0-9A-F]+)\}')?/gu)].map(([, from, to]) => [Number.parseInt(from, 16), Number.parseInt(to ?? from, 16)]);
    };
    const [counted, eastAsian] = [ranges('look_alike'), ranges('east_asian')];
    assert.ok(counted.length > 10 && eastAsian.length > 10, 'the broker’s rule isn’t where it was');
    const within = (list, point) => list.some(([from, to]) => from <= point && point <= to);
    const boxed = text => otherLetters(text).map(({ letters }) => letters).join('');
    const wrong = [];
    // By themselves, and each beside a plain letter, where an East Asian one counts too.
    for (let first = 0; first <= 0x10FFFF; first += 0x100) {
        const points = Array.from({ length: 0x100 }, (_, at) => first + at);
        const counts = point => {
            const plain = point < 0x80 || (point >= 0xC0 && point <= 0x17E && point !== 0x131);
            return !plain && (within(counted, point) || (/\p{Alphabetic}/u.test(String.fromCodePoint(point)) && !within(eastAsian, point)));
        };
        const letters = which => String.fromCodePoint(...points.filter(which));
        const alone = points.map(point => String.fromCodePoint(point)).join(first === 0 ? ' ' : '');
        const beside = points.map(point => `x${String.fromCodePoint(point)}`).join('');
        if (boxed(alone) !== letters(counts) || boxed(beside) !== letters(point => counts(point) || within(eastAsian, point)))
            wrong.push(first.toString(16));
    }
    assert.deepEqual(wrong, [], 'somewhere from these on');
    // A word ends where the broker's does.
    for (const [line, letters] of [['x\u30FCy = 1', '\u30FC'], ['\u30CB\u5B9F 1', ''], ['\u5B9F_\u884C', ''], ['2026\u5E74', '\u5E74'], ['Python\u5B9F\u884C', '\u5B9F\u884C'], ['a.\u5B9F', ''], ['\u5B9F\uFF01a', ''], ['th\u1EDDi', '\u1EDD']])
        assert.equal(boxed(line), letters, line);
});
test('Schedules says which file a script was taken from, and reads the approved copy back', async () => {
    const asked = [];
    const ctx = app({ file: '/workspace/rain.py', isStopped: false }, { kind: 'script', text: 'print(1)\nprint("\u05D0")\n' }, asked);
    const page = renderSchedule(ctx);
    assert.match(text(page), /Runs the copy you approved of \/workspace\/rain\.py\./u);
    named(page, 'Show script').listeners.get('click')();
    await flush();
    openJobDetail(ctx, JOB.id);
    named(ctx.opened[1].body, 'Show script').listeners.get('click')();
    await flush();
    assert.deepEqual(asked, [JOB.id, JOB.id]);
    assert.equal(ctx.opened[0].title, 'The script you approved');
    // Read back, it's laid out as on its card: numbered, left to right whatever its letters, and each that isn't plain in a box.
    for (const { body } of [ctx.opened[0], ctx.opened[2]]) {
        assert.deepEqual(code(body), ['print(1)', 'print("Not a plain letter, U+05D0: \u05D0")']);
        const [list, ...others] = findAll(body, element => element.getAttribute('class') === 'program-lines');
        assert.deepEqual([list.tagName, list.getAttribute('dir'), others.length], ['ol', 'ltr', 0]);
        assert.equal(findAll(list, element => element.tagName === 'mark').length, 1, 'its letter isn’t boxed');
    }
    assert.deepEqual(ctx.said, []);
});
test('a script that can’t be shown says why, and an agent’s schedule has none to show', async () => {
    const why = 'The copy you approved is missing.';
    const ctx = app({ file: '/workspace/rain.py', isStopped: true }, { kind: 'none', why });
    named(renderSchedule(ctx), 'Show script').listeners.get('click')();
    await flush();
    assert.deepEqual([ctx.said, ctx.opened], [[[why, true]], []]);
    assert.equal(named(renderSchedule(app(undefined)), 'Show script'), undefined);
    const older = app({ file: '/workspace/rain.py', isStopped: false });
    delete older.attention.readScript;
    assert.equal(named(renderSchedule(older), 'Show script'), undefined);
});
