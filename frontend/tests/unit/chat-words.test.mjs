// The words at the top of a chat stay there when its width changes (#1375): the chat's own places, over a page of one
// font, whose lines are 20 pixels high and hold as many characters as the page is wide.
import test from 'node:test';
import assert from 'node:assert/strict';
import { ChatPlaces } from '../../dist/app/app/chat-place.js';
import { chatBox } from '../../dist/app/app/chat-words.js';
const LINE = 20;
/** Where the page's own top is: a chat isn't at the top of the window. */
const TOP = 90;
/** The characters whose places were asked for. */
let measured = 0;
class Text {
    constructor(textContent) { this.textContent = textContent; }
}
/** A message of paragraphs, or something else in the chat, known by the `key` or, with no id, by nothing. A paragraph that's a number is a picture that high. */
class Row {
    key = 'data-message-id';
    constructor(id, ...parts) { Object.assign(this, { id, parts: parts.map(part => typeof part === 'number' ? part : new Text(part)) }); }
    getAttribute(name) { return name === this.key ? this.id : null; }
    getBoundingClientRect() { return this.stream.rect(this.top, this.height); }
}
globalThis.NodeFilter = { SHOW_TEXT: 4 };
globalThis.document = {
    createTreeWalker(row, show) {
        assert.equal(show, NodeFilter.SHOW_TEXT);
        const left = row.parts.filter(part => part instanceof Text);
        return { nextNode: () => left.shift() ?? null };
    },
    createRange: () => ({
        setStart(text, at) { Object.assign(this, { text, from: at }); },
        setEnd(text, at) { assert.equal(text, this.text); this.to = at; },
        getBoundingClientRect() { measured++; return this.text.isHidden ? { top: 0, bottom: 0, height: 0 } : this.text.stream.lines(this.text, this.from, this.to); },
    }),
};
/** The chat's box in the page, laid out anew at each width. */
class Stream {
    #top = 0;
    clientHeight = 200;
    clientWidth = 40;
    /** The ways to messages that aren't drawn, which it has. */
    more = [];
    /** Where it is in the window. */
    y = TOP;
    constructor(...rows) { this.rows = rows; }
    querySelector(selector) {
        void this.scrollHeight;
        if (selector === '#chat-earlier' || selector === '#chat-later')
            return this.more.includes(selector) ? {} : null;
        return selector === '.chat-column' && this.rows ? { children: this.rows } : null;
    }
    get scrollHeight() {
        let top = 0;
        for (const row of this.rows ?? []) {
            Object.assign(row, { stream: this, top });
            for (const part of row.parts) {
                if (part instanceof Text)
                    Object.assign(part, { stream: this, top });
                top += part instanceof Text ? part.isHidden ? 0 : Math.ceil(part.textContent.length / this.clientWidth) * LINE : part;
            }
            row.height = top - row.top;
            top += LINE / 2;
        }
        return top;
    }
    rect(top, height) { return { top: this.y + top - this.#top, bottom: this.y + top + height - this.#top, height }; }
    lines(text, from, to) {
        const [first, last] = [from, to - 1].map(at => Math.floor(at / this.clientWidth));
        return this.rect(text.top + first * LINE, (last - first + 1) * LINE);
    }
    getBoundingClientRect() { return { top: this.y }; }
    get scrollTop() { return this.#top; }
    set scrollTop(top) { this.#top = Math.min(Math.max(0, top), Math.max(0, this.scrollHeight - this.clientHeight)); }
    /** The line at the top: whose it is, the character it begins with, and how far above the top it begins. */
    get atTop() {
        void this.scrollHeight;
        for (const { id, parts } of this.rows)
            for (const [part, text] of parts.entries())
                for (let from = 0; text instanceof Text && !text.isHidden && from < text.textContent.length; from += this.clientWidth) {
                    const { top, bottom } = this.lines(text, from, from + 1);
                    if (bottom > this.y)
                        return { id, part, from, above: this.y - top };
                }
        return null;
    }
}
/** Whether the line at the top of `stream` has the character that the line `was` began with. */
function has(stream, was) {
    const { id, part, from } = stream.atTop;
    return id === was.id && part === was.part && from <= was.from && was.from < from + stream.clientWidth;
}
const words = many => 'word '.repeat(many);
const chat = () => [
    new Row('m1', words(30)), new Row(null, words(20)), new Row('m2', words(100), words(3), words(60)), new Row('m3', words(8)),
    new Row('m4', words(200)), new Row('m5', words(40)), new Row('m6', words(90)),
];
/** A chat left with its top at `top`. */
function left(top, rows = chat()) {
    const [places, stream] = [new ChatPlaces(), new Stream(...rows)];
    places.draw('one', chatBox(stream), 'said');
    stream.scrollTop = top;
    places.look('one', chatBox(stream));
    return { places, stream };
}
const sized = ({ places, stream }, clientWidth) => { stream.clientWidth = clientWidth; stream.scrollTop += 0; places.look('one', chatBox(stream)); };
/** The same chat drawn anew at a width, with what else is in it. */
function drawn({ places, stream }, clientWidth = stream.clientWidth, rows = stream.rows, said = 'said') {
    const next = new Stream(...rows);
    next.clientWidth = clientWidth;
    places.draw('one', chatBox(next), said);
    return { places, stream: next };
}
/** The same chat with other rows drawn, and the ways to more it has then. */
function partOf({ places, stream }, rows, more) {
    const next = Object.assign(new Stream(...rows), { more });
    return { places, stream: next, near: places.draw('one', chatBox(next), 'said') };
}
test('at the very top of what is drawn, earlier messages come above the words in sight; at the chat\'s own top it stays there', () => {
    const rows = chat(), before = [new Row('b1', words(90)), new Row('b2', words(35))];
    const places = new ChatPlaces(), stream = Object.assign(new Stream(...rows), { more: ['#chat-earlier'] });
    places.draw('one', chatBox(stream), 'said');
    stream.scrollTop = 0;
    places.look('one', chatBox(stream));
    const after = partOf({ places, stream }, [...before, ...rows], []);
    assert.deepEqual(after.stream.atTop, { id: 'm1', part: 0, from: 0, above: 0 });
    after.stream.scrollTop = 0;
    places.look('one', chatBox(after.stream));
    assert.equal(partOf(after, [new Row('c1', words(50)), ...after.stream.rows], []).stream.scrollTop, 0);
});
test('the end of what is drawn isn\'t the chat\'s: later messages come below, and what is in sight stays', () => {
    const rows = chat(), more = ['#chat-later'];
    const places = new ChatPlaces();
    assert.equal(places.sight('one').isAtEnd, true, 'one nobody saw yet opens at its end');
    const stream = Object.assign(new Stream(...rows), { more });
    places.draw('one', chatBox(stream), 'said');
    for (const up of [0, 30]) {
        stream.scrollTop = stream.scrollHeight;
        stream.scrollTop -= up;
        assert.equal(places.look('one', chatBox(stream)), false, 'there\'s more to go to');
        assert.equal(places.sight('one').isAtEnd, false);
        const was = stream.atTop;
        // The last part, with which the chat is drawn to its end.
        for (const left of [more, []]) {
            const after = partOf({ places, stream }, [...rows, new Row('n1', words(80)), new Row('n2', words(200))], left);
            assert.deepEqual([after.stream.atTop, after.near], [was, false]);
            places.look('one', chatBox(stream));
        }
    }
    // Near its end, and then taken to an old message: what's said meanwhile doesn't pull it down either.
    const close = left(9999);
    close.stream.scrollTop -= 30;
    assert.equal(close.places.look('one', chatBox(close.stream)), true);
    const old = partOf(close, rows, more), was = old.stream.atTop;
    const said = Object.assign(new Stream(...rows, new Row('n1', words(80))), { more });
    assert.equal(old.places.draw('one', chatBox(said), 'said more'), false);
    assert.deepEqual(said.atTop, was);
    const whole = partOf({ places, stream }, rows, []);
    whole.stream.scrollTop = whole.stream.scrollHeight;
    assert.deepEqual([places.look('one', chatBox(whole.stream)), places.sight('one').isAtEnd], [true, true]);
});
test('taken to an old message, it holds what is in sight there, whatever is added above', () => {
    const { places, stream } = left(100);
    const other = [new Row('o1', words(300)), new Row('o2', words(300)), new Row('o3', words(300))];
    const old = partOf({ places, stream }, other, ['#chat-earlier', '#chat-later']);
    const was = old.stream.atTop;
    assert.equal(places.sight('one').top, was.id);
    // Added to the box that's there, as while the owner scrolls: the same words are at the top.
    old.stream.rows = [new Row('o0', words(500)), ...other];
    places.look('one', chatBox(old.stream));
    assert.deepEqual(old.stream.atTop, was);
});
test('with the words at the top gone from the chat, it holds on to what is in sight then', () => {
    const at = left(100);
    const gone = at.places.sight('one').top;
    const next = partOf(at, at.stream.rows.filter(row => row.id !== gone), []);
    const now = next.places.sight('one').top;
    assert.ok(now !== null && now !== gone);
    const was = [next.stream.scrollTop, next.stream.scrollHeight];
    next.stream.rows = [new Row('b1', words(400)), ...next.stream.rows];
    next.places.look('one', chatBox(next.stream));
    assert.equal(next.stream.scrollTop - was[0], next.stream.scrollHeight - was[1]);
});
test('its first message asked for from its end, it\'s drawn at its very top and stays there', () => {
    const { places } = left(9999);
    assert.equal(places.sight('one').isAtEnd, true);
    places.start('one');
    assert.deepEqual(places.sight('one'), { isAtEnd: false, top: null });
    const first = Object.assign(new Stream(new Row('a1', words(700)), new Row('a2', words(300))), { more: ['#chat-later'] });
    assert.equal(places.draw('one', chatBox(first), 'said'), false);
    assert.equal(first.scrollTop, 0);
    // What's said at its end meanwhile doesn't move it.
    assert.equal(places.draw('one', chatBox(first), 'said more'), false);
    assert.equal(first.scrollTop, 0);
    assert.deepEqual(new ChatPlaces().sight('one'), { isAtEnd: true, top: null });
    // Asked for from further up, the words there are let go of, though they're drawn at the top too.
    const up = left(100);
    assert.notEqual(up.places.sight('one').top, null);
    up.places.start('one');
    assert.equal(up.places.sight('one').top, null);
    up.stream.scrollTop = 0;
    up.places.draw('one', chatBox(up.stream), 'said');
    assert.equal(up.stream.scrollTop, 0);
});
test('left at its very top and drawn from further down, it holds on to what is in sight', () => {
    const at = left(0);
    assert.deepEqual(at.places.sight('one'), { isAtEnd: false, top: null });
    // Drawn as it was, it's at its top still.
    assert.equal(at.places.draw('one', chatBox(at.stream), 'said'), false);
    assert.equal(at.places.sight('one').top, null);
    const part = Object.assign(new Stream(new Row('b1', words(700)), new Row('b2', words(300))), { more: ['#chat-earlier'] });
    at.places.draw('one', chatBox(part), 'said');
    assert.equal(at.places.sight('one').top, 'b1');
    part.rows = [new Row('a9', words(400)), ...part.rows];
    const was = part.scrollTop;
    at.places.look('one', chatBox(part));
    assert.ok(part.scrollTop > was, 'what is added above it moved it');
});
test('the words at the top are in the line at the top at every width, and exactly where they were at the first', () => {
    for (let top = 0; top < 1200; top += 7) {
        const at = left(top);
        const was = at.stream.atTop;
        for (const width of [18, 25, 61, 90]) {
            sized(at, width);
            // Nothing to hold on to where the chat has less above its end than there is in sight.
            if (at.stream.scrollTop + at.stream.clientHeight < at.stream.scrollHeight)
                assert.ok(was.id === null || has(at.stream, was), `${top}, ${width} wide: ${JSON.stringify([was, at.stream.atTop])}`);
            const again = drawn(at, width).stream;
            assert.equal(again.scrollTop, at.stream.scrollTop, 'drawn anew it is the same');
        }
        sized(at, 40);
        assert.deepEqual([at.stream.scrollTop, at.stream.atTop], [top, was]);
    }
});
test('older messages put in above move nothing in sight, whatever the width', () => {
    const at = left(500);
    const was = at.stream.atTop;
    const older = drawn(at, 40, [new Row('m0', words(70)), ...at.stream.rows]);
    assert.notEqual(older.stream.scrollTop, 500);
    assert.deepEqual(older.stream.atTop, was);
    const narrow = drawn(older, 25, [new Row('m-1', words(40)), ...older.stream.rows]);
    assert.ok(has(narrow.stream, was));
    assert.deepEqual(drawn(narrow, 40).stream.atTop, was);
});
test('a message read while it is being written is not moved by its new words, at its width or another', () => {
    const last = words(300);
    const rows = () => [new Row('m1', words(30)), new Row('m2', last)];
    const at = left(400, rows());
    const was = at.stream.atTop;
    const more = drawn(at, 40, [at.stream.rows[0], new Row('m2', `${last}${words(200)}`)], 'more');
    assert.deepEqual([more.stream.scrollTop, more.stream.atTop], [400, was]);
    const narrow = drawn(more, 20);
    assert.ok(has(narrow.stream, was));
    const again = drawn(narrow, 20, [at.stream.rows[0], new Row('m2', `${last}${words(900)}`)], 'still more');
    assert.equal(again.stream.scrollTop, narrow.stream.scrollTop);
});
test('under a picture, or what is known by nothing, the next words are held', () => {
    const rows = [new Row('m1', words(30)), new Row('picture', 300), new Row(null, words(40)), new Row('m2', words(60)), new Row('m3', words(100))];
    const at = left(200, rows);
    const place = ({ stream }) => { void stream.scrollHeight; return stream.lines(rows[3].parts[0], 0, 1).top; };
    const was = place(at);
    assert.ok(was > TOP + LINE);
    sized(at, 25);
    assert.equal(place(at), was);
});
test('what the agent gave in no reply shown, and a message not sent yet, are held by their own words', () => {
    for (const key of ['data-chat-part', 'data-outbox-id']) {
        const rows = [Object.assign(new Row('apart', words(100)), { key }), ...chat()];
        const at = left(130, rows);
        const was = at.stream.atTop;
        assert.equal(was.id, 'apart');
        sized(at, 18);
        assert.ok(has(at.stream, was), JSON.stringify([key, was, at.stream.atTop]));
        sized(at, 40);
        assert.deepEqual([at.stream.scrollTop, at.stream.atTop], [130, was]);
    }
});
test('at its very top it stays there, whatever is first in it', () => {
    for (const first of [new Row('m0', words(9)), new Row(null, words(40)), new Row('picture', 300), Object.assign(new Row('apart', words(40)), { key: 'data-chat-part' })]) {
        const at = left(0, [first, ...chat()]);
        for (const width of [18, 61, 40]) {
            sized(at, width);
            assert.equal(at.stream.scrollTop, 0);
            assert.equal(drawn(at, width).stream.scrollTop, 0);
        }
    }
    // Moved there as its width changed too, from near or far.
    for (const top of [100, 900]) {
        const at = left(top);
        at.stream.clientWidth = 25;
        at.stream.scrollTop = 0;
        at.places.look('one', chatBox(at.stream));
        assert.equal(at.stream.scrollTop, 0);
        sized(at, 40);
        assert.equal(at.stream.scrollTop, 0);
    }
});
test('scrolled as its width changes, it goes on from the words that were at the top', () => {
    for (const step of [-20, 20, 45])
        for (const top of [300, 500])
            for (const widths of [[25], [61], [35, 30, 25, 20]]) {
                const at = left(top);
                const still = left(top);
                for (const width of widths) {
                    // The same, and only then scrolled.
                    sized(still, width);
                    still.stream.scrollTop += step;
                    still.places.look('one', chatBox(still.stream));
                    at.stream.clientWidth = width;
                    // The browser's own doing: it holds no more than there is.
                    at.stream.scrollTop += 0;
                    at.stream.scrollTop += step;
                    at.places.look('one', chatBox(at.stream));
                    assert.equal(at.stream.scrollTop, still.stream.scrollTop, JSON.stringify([step, top, width]));
                    assert.deepEqual(at.stream.atTop, still.stream.atTop);
                }
            }
});
test('scrolled up from its end as its width changes, or put at a nearer end by the browser, it is that far above it', () => {
    const over = ({ stream }) => stream.scrollHeight - stream.clientHeight - stream.scrollTop;
    for (const width of [25, 61]) {
        const at = left(0);
        at.stream.scrollTop = at.stream.scrollHeight;
        at.places.look('one', chatBox(at.stream));
        at.stream.clientWidth = width;
        at.stream.scrollTop += 0;
        at.stream.scrollTop -= 80;
        assert.equal(at.places.look('one', chatBox(at.stream)), false);
        assert.equal(over(at), 80, `${width} wide`);
    }
    // Left above its end, and put at its new one: its words first, then as far up as the owner went.
    const [at, still] = [left(900), left(900)];
    sized(still, 61);
    const words = still.stream.scrollTop;
    at.stream.clientWidth = 61;
    at.stream.scrollTop += 0;
    const end = at.stream.scrollTop;
    assert.ok(words < end - 2 && end < 900, `${words}, ${end}`);
    at.stream.scrollTop -= 30;
    at.places.look('one', chatBox(at.stream));
    assert.equal(at.stream.scrollTop, words - 30);
});
test('sent to its end, or far off, as its width changes, it is there', () => {
    const at = left(500);
    at.stream.clientWidth = 25;
    at.stream.scrollTop = at.stream.scrollHeight;
    at.places.look('one', chatBox(at.stream));
    sized(at, 18);
    assert.equal(at.stream.scrollTop, at.stream.scrollHeight - 200);
    // From near it too, by less than what's in sight.
    const near = left(700);
    near.stream.clientWidth = 61;
    near.stream.scrollTop = near.stream.scrollHeight;
    assert.ok(near.stream.scrollTop - 700 < 200 && near.stream.scrollTop > 700);
    near.places.look('one', chatBox(near.stream));
    sized(near, 18);
    assert.equal(near.stream.scrollTop, near.stream.scrollHeight - 200);
    const far = left(100);
    far.stream.clientWidth = 25;
    far.stream.scrollTop = 1000;
    far.places.look('one', chatBox(far.stream));
    assert.equal(far.stream.scrollTop, 1000);
});
test('going to its latest while its width changes, a scroll up stops it where it is', () => {
    const at = left(300);
    at.places.go('one');
    at.stream.scrollTop = 700;
    at.places.look('one', chatBox(at.stream));
    at.stream.clientWidth = 25;
    at.stream.scrollTop = 660;
    at.places.look('one', chatBox(at.stream));
    assert.equal(at.stream.scrollTop, 660);
});
test('a notice over the chat moves its box in the window, and nothing in it', () => {
    const at = left(500);
    Object.assign(at.stream, { y: TOP + 48, clientHeight: 152 });
    at.places.look('one', chatBox(at.stream));
    assert.equal(at.stream.scrollTop, 500);
});
test('words that are not shown are passed over', () => {
    const at = left(0);
    at.stream.rows[3].parts.unshift(Object.assign(new Text(words(9)), { isHidden: true }));
    at.stream.scrollTop = at.stream.rows[3].top + 5;
    at.places.look('one', chatBox(at.stream));
    const was = at.stream.atTop;
    assert.deepEqual([was.id, was.part], ['m3', 1]);
    sized(at, 25);
    assert.ok(has(at.stream, was));
});
test('with its words gone, or no longer shown, it is as far down as it was', () => {
    for (const change of [rows => rows.filter(row => row.id !== 'm4'), rows => { rows[4].parts[0].isHidden = true; return rows; }, rows => { rows[4].parts[0].textContent = 'short'; return rows; }]) {
        const at = left(900);
        assert.equal(at.stream.atTop.id, 'm4');
        assert.equal(drawn(at, 20, change(at.stream.rows)).stream.scrollTop, 900);
    }
});
test('near its end the words are held too, and new ones still take it along', () => {
    for (const up of [2, 30, 59]) {
        const rows = chat();
        const end = left(0, rows).stream.scrollHeight - 200;
        const at = left(end - up, rows);
        const was = at.stream.atTop;
        sized(at, 20);
        assert.ok(has(at.stream, was), `${up} above`);
        assert.ok(at.stream.scrollHeight - 200 - at.stream.scrollTop >= 60, 'its end is further off now');
        const more = drawn(at, 20, [...rows, new Row('m7', words(30))], 'more');
        assert.equal(more.stream.scrollTop, more.stream.scrollHeight - 200);
    }
});
test('at its end nothing is held, or measured for it: it stays there', () => {
    for (const up of [0, 1]) {
        const rows = chat();
        const end = left(0, rows).stream.scrollHeight - 200;
        const at = left(end - 100, rows);
        measured = 0;
        at.stream.scrollTop = end - up;
        at.places.look('one', chatBox(at.stream));
        assert.equal(measured, 0);
        sized(at, 20);
        assert.equal(at.stream.scrollTop, at.stream.scrollHeight - 200);
    }
});
test('only the owner says which words: those shown at another width are not held in their place', () => {
    const at = left(700);
    const was = at.stream.atTop;
    for (const width of [25, 61, 18, 90, 33])
        sized(at, width);
    sized(at, 40);
    assert.deepEqual(at.stream.atTop, was);
    // Moved at that width, the new ones are.
    sized(at, 25);
    at.stream.scrollTop -= 300;
    at.places.look('one', chatBox(at.stream));
    const moved = at.stream.atTop;
    sized(at, 40);
    assert.ok(has(at.stream, moved));
    sized(at, 25);
    assert.deepEqual(at.stream.atTop, moved);
});
test('a long chat and a long message are not measured one by one', () => {
    let rows = 0;
    const many = Array.from({ length: 4000 }, (_, index) => Object.assign(new Row(`m${index}`, words(20)), { getBoundingClientRect() { rows++; return Row.prototype.getBoundingClientRect.call(this); } }));
    many[2000] = new Row('long', words(4000));
    const { places, stream } = left(0, many);
    stream.scrollTop = many[2000].top + 4000;
    [rows, measured] = [0, 0];
    places.look('one', chatBox(stream));
    assert.ok(rows < 20 && measured < 30, `${rows} messages and ${measured} runs of characters`);
});
test('a chat with nothing in it has no words to hold', () => {
    const stream = new Stream();
    assert.equal(chatBox(stream).first(), null);
    stream.rows = undefined;
    assert.equal(chatBox(stream).first(), null);
    assert.equal(chatBox(stream).find({ message: 'm1', character: 0 }), null);
});
