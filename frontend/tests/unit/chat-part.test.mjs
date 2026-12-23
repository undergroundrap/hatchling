// Which part of a long chat is drawn (#1407).
import test from 'node:test';
import assert from 'node:assert/strict';
import { ChatParts, MOST, PART } from '../../dist/app/app/chat-part.js';
const chat = count => Array.from({ length: count }, (_, at) => ({ id: `m${at}` }));
const parts = (isAtEnd = () => true) => new ChatParts(isAtEnd);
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
test('while the owner reads further up nothing is cut, whatever is said', () => {
    let isAtEnd = true;
    const part = parts(id => { assert.equal(id, 'one'); return isAtEnd; });
    drawn(part, chat(10));
    isAtEnd = false;
    assert.deepEqual(drawn(part, chat(900)), [0, 900, 'm0', 0]);
    isAtEnd = true;
    assert.deepEqual(drawn(part, chat(900)), [900 - PART, PART, `m${900 - PART}`, 0]);
});
test('going up draws more, to the first message and no further', () => {
    const part = parts(() => false);
    const messages = chat(2 * PART + 10);
    part.earlier('one', messages);
    assert.deepEqual(drawn(part, messages), [10, 2 * PART, 'm10', 0]);
    part.earlier('one', messages);
    part.earlier('one', messages);
    assert.deepEqual(drawn(part, messages), [0, 2 * PART + 10, 'm0', 0]);
    // Another chat has its own.
    assert.deepEqual(drawn(part, messages, 'two'), [PART + 10, PART, `m${PART + 10}`, 0]);
});
test('however far the owner goes, up or down, no more than four parts are drawn, and nothing between them is left out', () => {
    const part = parts(() => false);
    const messages = chat(1500);
    let [from, count, , after] = drawn(part, messages);
    for (let times = 0; from > 0; times += 1) {
        assert.ok(times < 50, 'it ends');
        part.earlier('one', messages);
        const next = drawn(part, messages);
        assert.equal(next[0], Math.max(0, from - PART));
        assert.ok(next[1] <= MOST && next[0] + next[1] >= from + PART, 'what was at the top is still there, with more below it');
        assert.equal(next[0] + next[1] + next[3], messages.length);
        [from, count, , after] = next;
    }
    assert.deepEqual([count, after], [MOST, 1500 - MOST]);
    // Something said meanwhile isn't drawn: it comes as the owner goes down.
    const more = chat(1510);
    assert.deepEqual(drawn(part, more), [0, MOST, 'm0', 1510 - MOST]);
    for (let times = 0; after > 0; times += 1) {
        assert.ok(times < 50, 'it ends');
        const before = drawn(part, more);
        part.later('one', more);
        const next = drawn(part, more);
        assert.ok(next[1] <= MOST && next[0] <= before[0] + before[1] - PART, 'what was at the bottom is still there, with more above it');
        after = next[3];
    }
    assert.deepEqual(drawn(part, more), [1510 - MOST, MOST, `m${1510 - MOST}`, 0]);
    // At its end again it follows what's said.
    assert.equal(drawn(part, chat(1511))[3], 0);
});
test('a tall window is filled, and what filled it isn\'t cut again at once', () => {
    const part = parts();
    const messages = chat(1500);
    let times = 0;
    while (part.canFill('one', messages)) {
        part.earlier('one', messages);
        times += 1;
        assert.ok(times < 10, 'it ends');
    }
    assert.deepEqual([times, ...drawn(part, messages)], [2, 1500 - 3 * PART, 3 * PART, `m${1500 - 3 * PART}`, 0]);
    assert.equal(parts().canFill('one', chat(PART)), false, 'all of it is drawn');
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
test('with an end of what was drawn gone, as after a new conversation, it starts over', () => {
    const part = parts(() => false);
    drawn(part, chat(200));
    assert.deepEqual(drawn(part, chat(100).map(({ id }) => ({ id: `new-${id}` }))), [100 - PART, PART, `new-m${100 - PART}`, 0]);
    part.reach('one', chat(500), 'm300');
    assert.deepEqual(drawn(part, chat(PART + 60)), [60, PART, 'm60', 0], 'its last is gone');
});
