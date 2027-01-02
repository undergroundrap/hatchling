// What the app reads again without being told: as a page opens, as the owner
// comes back to the window on any page, as another tab shows them something,
// and as their day ends. And that the app has all of it wired in.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
const listeners = new Map();
const target = {
    addEventListener: (name, handler) => { listeners.set(name, handler); },
    removeEventListener: (name, handler) => {
        if (listeners.get(name) === handler)
            listeners.delete(name);
    },
};
let timers = [];
globalThis.window = { ...target, setTimeout: (run, ms) => timers.push({ run, ms }), clearTimeout: (id) => { timers[id - 1] = undefined; } };
globalThis.document = { ...target, hidden: false, getElementById: () => null };
let now = 0;
Object.defineProperty(globalThis, 'performance', { value: { now: () => now }, configurable: true });
const { keepRead, readOnOpen } = await import('../../dist/app/app/keep-read.js');
function app(route = 'chat') {
    const did = [];
    const opens = name => ({ opened: () => { did.push(name); return Promise.resolve(); } });
    const later = name => () => { did.push(name); return Promise.resolve(); };
    let isNews = false;
    return {
        did, tell: () => { isNews = true; },
        ui: { route, saidFind: 'wrench' }, whatYouSaid: { ...opens('what they said'), left: () => { did.push('left'); } }, delivery: { connection: { kind: 'ready' } }, render: () => { did.push('drawn'); },
        attention: { ...opens('attention'), readNotes: later('where runs got to') }, review: opens('review'), ideas: opens('ideas'), feed: opens('feed'), inbox: opens('inbox'),
        agentFiles: { refresh: later('files') }, memoryDetails: { ...opens('memory page'), retry: later('memory') },
        happenings: { ...opens('happenings'), shownElsewhere: () => isNews },
    };
}
const ALL = ['attention', 'review', 'ideas', 'feed', 'files', 'memory'];
test('a page that opens has what Hatchling changes there without a word read again', async () => {
    for (const [route, reads] of [['notifications', ['left', 'happenings', ...ALL]], ['ideas', ['left', 'ideas']], ['memory', ['review', 'memory page', 'what they said']], ['chat', ['left']], ['schedule', ['left', 'where runs got to']]]) {
        const ctx = app(route);
        readOnOpen(ctx, route, 'press');
        assert.deepEqual(ctx.did, reads, route);
        assert.equal(ctx.ui.saidFind, route === 'memory' ? '' : 'wrench', 'opened, it looks for nothing');
        await new Promise(resolve => setImmediate(resolve));
    }
});
test('back at the window, what waits is read again once, whatever page is open, and all of it on Notifications', async () => {
    for (const [route, reads] of [['chat', ['inbox', 'attention', 'review']], ['schedule', ['inbox', 'attention', 'review']], ['notifications', ['inbox', ...ALL]]]) {
        const ctx = app(route);
        const stop = keepRead(ctx);
        now += 10000;
        listeners.get('visibilitychange')();
        listeners.get('focus')();
        assert.deepEqual(ctx.did, reads, route);
        await new Promise(resolve => setImmediate(resolve));
        stop();
        assert.deepEqual([...listeners.keys()], []);
    }
});
test('what another tab showed the owner is drawn here, and nothing when it changes nothing', () => {
    const ctx = app();
    const stop = keepRead(ctx);
    listeners.get('storage')();
    assert.deepEqual(ctx.did, []);
    ctx.tell();
    listeners.get('storage')();
    assert.deepEqual(ctx.did, ['drawn']);
    stop();
});
test('as the owner’s day ends, today becomes yesterday, that day and each after', (t) => {
    t.mock.timers.enable({ apis: ['Date'], now: new Date(2026, 10, 10, 23, 59, 30) });
    timers = [];
    const ctx = app();
    const stop = keepRead(ctx);
    assert.deepEqual(timers.map(({ ms }) => ms), [30000]);
    t.mock.timers.setTime(new Date(2026, 10, 11).getTime());
    timers[0].run();
    assert.deepEqual(ctx.did, ['drawn']);
    assert.equal(timers[1].ms, new Date(2026, 10, 12).getTime() - new Date(2026, 10, 11).getTime());
    stop();
    assert.equal(timers[1], undefined);
});
test('the app keeps read, and stops; and a page is read as it opens, by a press or by its address', () => {
    // It draws the whole app, so it isn't run here: that it calls these is read from it.
    const source = readFileSync(new URL('../../src/app/controller.ts', import.meta.url), 'utf8');
    const within = (from, what) => { const at = source.indexOf(from); return at >= 0 && source.slice(at, source.indexOf('\n    };', at)).includes(what); };
    assert.ok(source.includes('this.stopReading = keepRead(this);'));
    assert.ok(source.includes('this.stopReading();'));
    assert.ok(within('navigate = (route: Route', "readOnOpen(this, route, 'press');"));
    assert.ok(within('readLocation = ()', "readOnOpen(this, segment, 'address');"));
});
