// The most Hatchling takes of a thing is the broker's to say. The app has the
// numbers once, in src/session/limits.ts, and here they're read from the
// broker's own source: one changed there fails this until it's changed here.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { fitsIn, MOST_FRAME, MOST_MEMORIES, MOST_MEMORY, MOST_MEMORY_FILE, MOST_MESSAGE, overBy, utf8Bytes } from '../../dist/app/session/limits.js';
import { REFERENCE } from '../../dist/app/features/settings/import-memory.js';
const source = file => readFileSync(new URL(`../../../crates/${file}`, import.meta.url), 'utf8');
/** The constant `name` of the Rust file `file`, whose value is a product of whole numbers. */
function constant(file, name) {
    const found = [...source(file).matchAll(new RegExp(`^pub const ${name}: usize = ([\\d_]+(?: \\* [\\d_]+)*);$`, 'gmu'))];
    assert.equal(found.length, 1, `${name} in ${file}`);
    return found[0][1].split(' * ').reduce((product, number) => product * Number(number.replaceAll('_', '')), 1);
}
test('the app’s limits are the broker’s own (#1602)', () => {
    assert.deepEqual({ MOST_MESSAGE, MOST_FRAME, MOST_MEMORY, MOST_MEMORY_FILE, MOST_MEMORIES }, {
        MOST_MESSAGE: constant('hatchling-channel/src/hub.rs', 'MAX_INGRESS_TEXT_BYTES'),
        MOST_FRAME: constant('hatchling-core/src/framing.rs', 'MAX_FRAME_BYTES'),
        MOST_MEMORY: constant('hatchling-broker/src/memory_keep.rs', 'MAX_PROPOSAL_BYTES'),
        MOST_MEMORY_FILE: constant('hatchling-broker/src/memory_document.rs', 'MAX_SAVE_BYTES'),
        MOST_MEMORIES: constant('hatchling-broker/src/memory_document.rs', 'MAX_BULLETS'),
    });
    // What it measures them on: the words of a message alone, and a frame whole.
    assert.match(source('hatchling-broker/src/api_ops.rs'), /if text\.len\(\) > MAX_INGRESS_TEXT_BYTES \{/u);
    assert.match(source('hatchling-host/src/websocket.rs'), /let limit = if opcode == TEXT \{\s*MAX_FRAME_BYTES\s*\}/u);
});
test('no other file of the app has one of them written out (#1602)', () => {
    for (const file of ['features/feed/discuss', 'features/memory/note', 'features/settings/import-memory', 'features/chat/too-long', 'adapters/live/client', 'adapters/live/session'])
        assert.doesNotMatch(readFileSync(new URL(`../../src/${file}.ts`, import.meta.url), 'utf8'), /\b(?:\d+ \* 1024|16_?384|49_?152|65_?536)\b/u, file);
});
test('what an import leaves for a memory’s reference is what the broker writes after it (#1602)', () => {
    const [, before, after] = /pub fn reference\(id: &str\) -> String \{\s*format!\("(.*?)\{id\}(.*?)"\)/u.exec(source('hatchling-broker/src/memory_document.rs'));
    const [, prefix] = /let id = crate::approval::random_hex\("(.*?)"\)/u.exec(source('hatchling-broker/src/memory_keep.rs'));
    assert.match(source('hatchling-broker/src/approval.rs'), /const TOKEN_BYTES: usize = 32;[^]*fn random_hex\(prefix: &str\)[^}]*\[0u8; TOKEN_BYTES\]/u, 'an id has 64 digits');
    assert.equal(REFERENCE, ` ${before}user/${prefix}${'f'.repeat(64)}${after}`.length);
});
test('how much a text is over is said in the characters that would have to go, by bytes (#1602)', () => {
    for (const [text, most, by] of [
        ['', 0, null], ['abc', 3, null], ['abcd', 3, '1 character'], ['abcdef', 3, '3 characters'],
        ['é'.repeat(2), 4, null], ['é'.repeat(3), 4, '1 character'], ['ab語', 4, '1 character'], ['語'.repeat(4), 4, '3 characters'],
        // An emoji is one, though it's two units of the text and four bytes.
        ['ab🌱', 5, '1 character'], ['🌱🌱', 7, '1 character'], ['🌱🌱', 3, '2 characters'], ['🌱a', 4, '1 character'],
        ['\u07ff', 1, '1 character'], ['\u0800', 2, '1 character'], ['\u007f', 0, '1 character'], ['x'.repeat(5000), 1000, '4,000 characters'],
        // Of several, each is counted whole.
        ['🌱'.repeat(5), 0, '5 characters'], ['a\u0800\u0800', 1, '2 characters'],
    ]) {
        assert.equal(overBy(text, most), by, JSON.stringify([text.slice(0, 9), most]));
        assert.equal(fitsIn(text, most), by === null);
    }
    assert.equal(utf8Bytes('aé語🌱'), 10);
});
