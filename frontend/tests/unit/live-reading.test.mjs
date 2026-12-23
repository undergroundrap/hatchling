import test from 'node:test';
import assert from 'node:assert/strict';
const { Reading } = await import('../../dist/app/adapters/live/reading.js');
test('who asks while a list is read waits for the newest read, whichever ends first, and starts another only once it ended', async () => {
    const reading = new Reading(), older = Promise.withResolvers(), newer = Promise.withResolvers();
    let started = 0;
    const read = () => { started++; return Promise.resolve(); };
    const first = reading.start(older.promise);
    const second = reading.start(newer.promise);
    older.resolve();
    await first;
    // The older one's end is not the newer one's.
    assert.equal(reading.join(read), second);
    assert.equal(started, 0);
    newer.resolve();
    await second;
    await reading.join(read);
    assert.equal(started, 1);
});
test('a read that throws is over too', async () => {
    const reading = new Reading();
    await assert.rejects(reading.start(Promise.reject(new Error('gone'))), /gone/u);
    let started = 0;
    await reading.join(() => { started++; return Promise.resolve(); });
    assert.equal(started, 1);
});
