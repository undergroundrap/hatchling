// A look inside a file the agent gave (#521): which files have one, and what
// is kept of the bytes. As it's shown is file-out.test.mjs's and
// library-page.test.mjs's; how it's read and checked, live-agent-files.test.mjs's.
import test from 'node:test';
import assert from 'node:assert/strict';
import { LOOK_BYTES, LOOK_CHARACTERS, LOOK_LINES, lookable, looked } from '../../dist/app/session/file-look.js';
const bytes = (text) => new TextEncoder().encode(text);
test('a text file up to 1 MB can be looked inside, by its last ending in any case; no other can', () => {
    assert.equal(LOOK_BYTES, 1048576);
    for (const name of ['a.md', 'a.TXT', 'a.csv', 'a.json', 'server.log', 'a.py', 'a.rs', 'page.html', 'drawing.svg', 'a.exe.txt'])
        assert.equal(lookable({ name, bytes: 10 }), 'yes', name);
    for (const name of ['a.pdf', 'a.png', 'a.zip', 'a.docx', 'a.exe', 'a.txt.exe', 'md', '.', 'notes', 'a.constructor'])
        assert.equal(lookable({ name, bytes: 10 }), 'no', name);
    assert.deepEqual([LOOK_BYTES, LOOK_BYTES + 1].map(size => lookable({ name: 'a.md', bytes: size })), ['yes', 'too_big']);
    assert.equal(lookable({ name: 'a.pdf', bytes: LOOK_BYTES + 1 }), 'no');
});
test('only the start is kept: so many lines, and so many whole characters', () => {
    assert.deepEqual([LOOK_LINES, LOOK_CHARACTERS], [40, 4000]);
    assert.deepEqual(looked(bytes('# Notes\n\n**one**\n')), { kind: 'shown', text: '# Notes\n\n**one**', cut: false });
    const lines = (count) => Array.from({ length: count }, (_, at) => `line ${at + 1}`).join('\n');
    assert.deepEqual(looked(bytes(lines(40))), { kind: 'shown', text: lines(40), cut: false });
    assert.deepEqual(looked(bytes(`${lines(40)}\n`)), { kind: 'shown', text: lines(40), cut: false });
    assert.deepEqual(looked(bytes(lines(41))), { kind: 'shown', text: lines(40), cut: true });
    assert.deepEqual(looked(bytes('x'.repeat(4000))), { kind: 'shown', text: 'x'.repeat(4000), cut: false });
    assert.deepEqual(looked(bytes('x'.repeat(LOOK_BYTES))), { kind: 'shown', text: 'x'.repeat(4000), cut: true });
    // A character of two units is one, and never cut in two.
    assert.deepEqual(looked(bytes(`x${'😀'.repeat(4000)}`)), { kind: 'shown', text: `x${'😀'.repeat(3999)}`, cut: true });
    assert.deepEqual(looked(bytes('😀'.repeat(4000))), { kind: 'shown', text: '😀'.repeat(4000), cut: false });
    // Every kind of line's end is one.
    assert.equal(looked(bytes('a\r\nb\rc\nd')).text, 'a\nb\nc\nd');
});
test('a hidden character at the very start is kept, to be shown by its code', () => {
    assert.deepEqual(looked(bytes('\uFEFFhi')), { kind: 'shown', text: '\uFEFFhi', cut: false });
    assert.deepEqual(looked(bytes('\uFEFF')), { kind: 'shown', text: '\uFEFF', cut: false });
});
test('empty lines alone are said to be that, and what comes after them isn\'t hidden', () => {
    for (const said of ['\n', '\r\n \n\t\n', '   ', '\n'.repeat(500)])
        assert.deepEqual(looked(bytes(said)), { kind: 'nothing', detail: 'There’s nothing to see in it but empty lines.' });
    for (const said of [`${'\n'.repeat(500)}rm -rf`, `${' '.repeat(5000)}rm -rf`])
        assert.deepEqual(looked(bytes(said)), { kind: 'nothing', detail: 'It starts with empty lines, so there’s nothing to see here. Download it to read the rest.' });
    assert.equal(looked(bytes(`${'\n'.repeat(39)}x`)).kind, 'shown');
});
test('bytes that aren\'t all text show nothing, and an empty file says so', () => {
    const none = { kind: 'nothing', detail: 'It isn’t plain text, so there’s nothing to show. You can still download it.' };
    assert.deepEqual(looked(bytes('a\0b')), none);
    // However far in, and past what would be shown.
    assert.deepEqual(looked(Uint8Array.from([...bytes('x'.repeat(5000)), 0xff])), none);
    assert.deepEqual(looked(Uint8Array.from([...bytes('x'.repeat(5000)), 0])), none);
    assert.deepEqual(looked(Uint8Array.from([0xc3])), none);
    assert.deepEqual(looked(Uint8Array.from([0xff, 0xfe, 0x61, 0x00])), none);
    assert.deepEqual(looked(new Uint8Array(0)), { kind: 'nothing', detail: 'The file is empty.' });
});
