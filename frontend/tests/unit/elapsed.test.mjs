import test from 'node:test';
import assert from 'node:assert/strict';
import { QUIET_MS, elapsedWords, quietLong } from '../../dist/app/components/elapsed.js';
test('the time a run has taken is said in a few plain words, never as a fraction of anything', () => {
    const cases = [
        [0, '0 s'],
        [999, '0 s'],
        [1000, '1 s'],
        [59999, '59 s'],
        [60000, '1 min 0 s'],
        [125000, '2 min 5 s'],
        [3599000, '59 min 59 s'],
        [3600000, '1 h 0 min'],
        [3840000, '1 h 4 min'],
        [90000000, '25 h 0 min'],
    ];
    for (const [ms, words] of cases)
        assert.equal(elapsedWords(ms), words, String(ms));
});
test('a model is quiet long enough to say so after a minute, from a time that can be read (#872)', () => {
    const since = '2026-11-30T18:00:00Z';
    const at = Date.parse(since);
    assert.equal(QUIET_MS, 60000);
    assert.equal(quietLong(since, at), false);
    assert.equal(quietLong(since, at + 59999), false);
    assert.equal(quietLong(since, at + 60000), true);
    assert.equal(quietLong(since, at + 600000), true);
    assert.equal(quietLong('not a time', at + 600000), false);
});
