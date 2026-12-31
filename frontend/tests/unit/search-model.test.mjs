// What the search decides without a page: which results are listed when there
// are more than it lists, and what it says it couldn't look through.
import test from 'node:test';
import assert from 'node:assert/strict';
import { listedResults, resultKey, searchedWords, searchWorkspace } from '../../dist/app/features/search/search-model.js';
const some = (kind, count) => Array.from({ length: count }, (_, at) => ({ id: `${kind}-${at}`, kind, title: `${kind} ${at}`, preview: '', time: '', icon: 'file' }));
const counts = (items) => Object.fromEntries(['chat', 'given', 'inbox', 'goal', 'memory'].map(kind => [kind, items.filter(item => item.kind === kind).length]));
test('forty results are listed, each kind with room for its first few, in the order they were found', () => {
    const found = [...some('chat', 3), ...some('given', 60), ...some('inbox', 12), ...some('goal', 2), ...some('memory', 9)];
    const { listed, more } = listedResults(found);
    assert.equal(more, true);
    assert.deepEqual(counts(listed), { chat: 3, given: 25, inbox: 5, goal: 2, memory: 5 });
    assert.deepEqual(listed, found.filter(item => listed.includes(item)));
    assert.equal(listed.find(item => item.kind === 'memory').id, 'memory-0');
    // The room files don't take goes to the next.
    assert.deepEqual(counts(listedResults([...some('given', 10), ...some('memory', 60)]).listed), { chat: 0, given: 10, inbox: 0, goal: 0, memory: 30 });
    // All of them, when they fit: nothing is left out.
    for (const fits of [some('given', 40), [...some('chat', 1), ...some('memory', 39)], []])
        assert.deepEqual(listedResults(fits), { listed: fits, more: false });
    assert.equal(listedResults(some('given', 41)).more, true);
});
test('the one chosen stays listed while it’s found, in the place of the last of its kind', () => {
    const found = [...some('given', 60), ...some('goal', 1), ...some('memory', 9)];
    const pushed = found.find(item => item.id === 'memory-8');
    // Its words may be others by now: it's the same one.
    const { listed } = listedResults(found, { ...pushed, preview: 'as it was' });
    assert.equal(listed.length, 40);
    assert.deepEqual(listed.filter(item => item.kind === 'memory').map(item => item.id), ['memory-0', 'memory-1', 'memory-2', 'memory-3', 'memory-8']);
    assert.ok(listed.includes(pushed));
    // Listed anyway, or gone, it changes nothing.
    for (const chosen of [found[2], { ...pushed, id: 'gone' }, { ...pushed, kind: 'goal' }])
        assert.deepEqual(listedResults(found, chosen), listedResults(found));
    assert.notEqual(resultKey(pushed), resultKey({ ...pushed, kind: 'goal' }), 'an id is one of its kind alone');
});
test('a chat found by its words says which message has them, the newest', () => {
    const say = (id, text) => ({ id, chatId: 'main', kind: 'text', role: 'user', text, time: '' });
    const found = (query, more = []) => searchWorkspace({ chats: [{ id: 'main', title: 'Main', archived: false }], messages: [say('m1', 'Green tea'), say('m2', 'Black tea'), say('m3', 'Coffee'), ...more], artifacts: [], goals: [], memory: [] }, query, ['main']);
    assert.deepEqual([found('tea')[0].message, found('green')[0].message], ['m2', 'm1']);
    // Found by its name, or not searched for at all, it opens where it was left.
    assert.deepEqual([...found('main'), ...found('')].map(item => 'message' in item), [false, false]);
    // With the words in both, the message is what's shown and where it opens.
    const [both] = found('main', [say('m4', 'The main thing'), say('m5', 'And then')]);
    assert.deepEqual([both.message, both.preview], ['m4', 'The main thing']);
});
test('a search finds every match, for the list to choose from', () => {
    const memory = Array.from({ length: 70 }, (_, at) => ({ id: `m${at}`, kind: 'memory', title: 'Tea', body: 'Tea' }));
    assert.equal(searchWorkspace({ chats: [], messages: [], artifacts: [], goals: [], memory }, 'tea', []).length, 70);
});
test('a chat is named and previewed by what was said in it, not by what a tool did', () => {
    const message = (id, kind, words) => ({ id, chatId: 'main', kind, text: words, time: '' });
    const state = { chats: [{ id: 'main', title: 'Main', archived: false }], messages: [message('1', 'text', 'Order the **peas**'), message('2', 'activity', 'Used: Read a web page')], artifacts: [], goals: [], memory: [] };
    const [recent] = searchWorkspace(state, '', ['main']);
    assert.deepEqual([recent.title, recent.preview], ['Main chat', 'Order the peas']);
    assert.equal(searchWorkspace(state, 'main chat', [])[0].title, 'Main chat');
    assert.equal(searchWorkspace({ ...state, messages: state.messages.slice(1) }, '', ['main'])[0].preview, 'Used: Read a web page');
});
test('what wasn’t looked through is said, and a list read in part is never said to be read whole', () => {
    const list = (name, read, here = false) => ({ name, read, some: here });
    const said = (lists, found = true, more = false) => searchedWords(lists, { found, more });
    assert.equal(said([list('your goals', true), list('your memory', true, true)], false), '');
    assert.equal(said([list('your goals', false), list('files', false), list('your memory', false, true), list('x', true)]), 'Not searched, as Hatchling hasn’t listed them: your goals and files. Searched as last read, so newer ones may be missing: your memory.');
    assert.equal(said([list('a', false), list('b', false), list('c', false)]), 'Not searched, as Hatchling hasn’t listed them: a, b and c.');
    const chats = list('your chats', 'part', true);
    const PART = 'Searched only as far as Hatchling has sent them: your chats.';
    assert.equal(said([chats]), '', 'what was found says nothing of the rest');
    assert.equal(said([chats], false), PART);
    assert.equal(said([chats, list('your goals', false)]), `Not searched, as Hatchling hasn’t listed them: your goals. ${PART}`);
    assert.equal(said([chats, list('your goals', false, true)]), `Searched as last read, so newer ones may be missing: your goals. ${PART}`);
    const memory = { ...list('your memory', true, true), damaged: true };
    const SOME = 'Some of your memory can’t be read, so it wasn’t searched.';
    assert.equal(said([list('your goals', true), memory]), SOME, 'also beside what was found');
    assert.equal(said([chats, memory], false), `${SOME} ${PART}`);
    assert.equal(said([], true, true), 'Not every result is listed. Add a word to find the others.');
});
