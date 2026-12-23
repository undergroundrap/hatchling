// Which part of a long chat is drawn (#1407).
import test from 'node:test';
import assert from 'node:assert/strict';
import { ChatParts, MOST, PART } from '../../dist/app/app/chat-part.js';
const chat = count => Array.from({ length: count }, (_, at) => ({ id: `m${at}` }));
/** Where the owner is: at the end, unless a test says at which message. */
const END = { isAtEnd: true, top: null };
const at = top => ({ isAtEnd: false, top });
const parts = (sight = () => END) => new ChatParts(sight);
/** What's drawn: how many come before it, how many there are, the first, and how many come after. */
const drawn = (part, messages, chatId = 'one') => { const { earlier, drawn: rows, later } = part.of(chatId, messages); return [earlier, rows.length, rows[0]?.id, later]; };
test('a chat opens with its latest messages, a short one with all', () => {
    assert.deepEqual(drawn(parts(), []), [0, 0, undefined, 0]);
    assert.deepEqual(drawn(parts(), chat(PART)), [0, PART, 'm0', 0]);
    assert.deepEqual(drawn(parts(), chat(1500)), [1500 - PART, PART, `m${1500 - PART}`, 0]);
});
test('new messages don\'t move its start, and at its end it\'s cut again before it grows long', () => {
    const part = parts();
    assert.deepEqual(drawn(part, chat(10)), [0, 10, 'm0', 0]);
    assert.deepEqual(drawn(part, chat(3 * PART)), [0, 3 * PART, 'm0', 0]);
    assert.deepEqual(drawn(part, chat(3 * PART + 1)), [2 * PART + 1, PART, `m${2 * PART + 1}`, 0]);
});
test('while the owner reads further up, what they read stays drawn, and no more than four parts with it', () => {
    let sight = END;
    const part = parts(id => { assert.equal(id, 'one'); return sight; });
    drawn(part, chat(10));
    sight = at('m5');
    assert.deepEqual(drawn(part, chat(MOST)), [0, MOST, 'm0', 0], 'as many as that are left as they are');
    assert.deepEqual(drawn(part, chat(900)), [0, MOST, 'm0', 900 - MOST], 'what\'s said meanwhile isn\'t drawn');
    // Said in a chat left near its end: that end stays with it.
    const near = parts(() => at('m190'));
    near.reach('one', chat(200), 'm199');
    for (let times = 0; times < 4; times += 1)
        near.more('one', chat(200), 'earlier');
    const [earlier, count, , later] = drawn(near, chat(200));
    assert.deepEqual([earlier, count, later], [130, 70, 0]);
    // At the end again it's cut there.
    const long = parts(() => sight);
    sight = END;
    drawn(long, chat(10));
    sight = at('m5');
    long.more('one', chat(100), 'later');
    drawn(long, chat(150));
    sight = END;
    assert.deepEqual(drawn(long, chat(150)), [150 - PART, PART, `m${150 - PART}`, 0]);
});
test('at the chat\'s very top what\'s below goes, and under one that waits to be sent, what\'s above', () => {
    for (const [top, wanted] of [[null, [0, MOST, 'm0', 300 - MOST]], ['not-sent-yet', [300 - 60, 60, 'm240', 0]]]) {
        let sight = END;
        const part = parts(() => sight);
        drawn(part, chat(10));
        sight = at(top);
        assert.deepEqual(drawn(part, chat(300)), wanted);
    }
});
test('at the end of an old part, the owner isn\'t taken to the end of the chat', () => {
    const part = parts(), messages = chat(1500);
    part.reach('one', messages, 'm300');
    for (let times = 0; times < 3; times += 1)
        part.more('one', messages, 'earlier');
    assert.deepEqual(drawn(part, messages), [280 - 3 * PART, 4 * PART, `m${280 - 3 * PART}`, 1500 - 320]);
});
test('more is added at either end, next to what\'s there, to the first message and the last', () => {
    const part = parts(() => at('m300'));
    const messages = chat(1500);
    part.reach('one', messages, 'm300');
    const more = (way, all = messages) => { const added = part.more('one', all, way); return added && [added.earlier, added.drawn.length, added.drawn[0].id, added.later]; };
    assert.deepEqual(more('earlier'), [280 - PART, PART, `m${280 - PART}`, 1500 - 280]);
    assert.deepEqual(more('later'), [320, PART, 'm320', 1500 - 320 - PART]);
    // The next is past that.
    assert.deepEqual(more('later'), [320 + PART, PART, `m${320 + PART}`, 1500 - 320 - 2 * PART]);
    for (let from = 280 - PART; from > 0; from -= PART)
        assert.equal(more('earlier')[0], Math.max(0, from - PART));
    assert.equal(more('earlier'), null, 'there are none');
    // Drawn anew, what's far from the owner goes, on both sides.
    assert.deepEqual(drawn(part, messages), [300 - 60, MOST, 'm240', 1500 - 240 - MOST]);
    // To the end, and what's said then is drawn with the rest.
    const short = parts(() => at('m90'));
    short.reach('one', chat(100), 'm70');
    assert.deepEqual(short.more('one', chat(100), 'later').drawn.length, 10);
    assert.equal(short.more('one', chat(100), 'later'), null);
    assert.equal(drawn(short, chat(101))[3], 0);
});
test('nothing is added to a chat that\'s about to be drawn anew: its first or its last is gone', () => {
    const part = parts(() => at('m300'));
    assert.equal(part.more('one', chat(100), 'earlier'), null, 'never drawn');
    part.reach('one', chat(500), 'm300');
    const without = id => chat(500).filter(message => message.id !== id);
    assert.equal(part.more('one', without('m280'), 'earlier'), null);
    assert.equal(part.more('one', without('m319'), 'later'), null);
    assert.equal(part.more('one', without('m300'), 'later').drawn[0].id, 'm320');
});
test('an earlier message is reached with some before and after it, and the end from anywhere', () => {
    const part = parts();
    const messages = chat(1500);
    drawn(part, messages);
    assert.equal(part.reach('one', messages, 'gone'), false);
    assert.equal(drawn(part, messages)[0], 1500 - PART);
    for (const [id, wanted] of [['m300', [300 - PART / 2, PART, `m${300 - PART / 2}`, 1200 - PART / 2]], ['m3', [0, 3 + PART / 2, 'm0', 1497 - PART / 2]], ['m1499', [1499 - PART / 2, 1 + PART / 2, `m${1499 - PART / 2}`, 0]]]) {
        assert.equal(part.reach('one', messages, id), true);
        assert.deepEqual(drawn(part, messages), wanted);
    }
    part.reach('one', messages, 'm300');
    part.latest('one');
    assert.deepEqual(drawn(part, messages), [1500 - PART, PART, `m${1500 - PART}`, 0]);
});
test('with an end of what was drawn gone, as many are drawn from where it was', () => {
    const part = parts(() => at('m300'));
    part.reach('one', chat(500), 'm300');
    const without = id => chat(500).filter(message => message.id !== id);
    assert.deepEqual(drawn(part, without('m280')), [280, 39, 'm281', 499 - 319]);
    part.reach('one', chat(500), 'm300');
    assert.deepEqual(drawn(part, without('m319')), [280, 40, 'm280', 499 - 320]);
    // Another conversation, or one that ends before: its latest.
    assert.deepEqual(drawn(part, chat(100).map(({ id }) => ({ id: `new-${id}` }))), [100 - PART, PART, `new-m${100 - PART}`, 0]);
    part.reach('one', chat(500), 'm300');
    assert.deepEqual(drawn(part, chat(PART + 60)), [60, PART, 'm60', 0]);
    // In another order, its last before its first.
    part.reach('one', chat(500), 'm300');
    assert.deepEqual(drawn(part, chat(500).reverse()), [500 - PART, PART, `m${PART - 1}`, 0]);
});
