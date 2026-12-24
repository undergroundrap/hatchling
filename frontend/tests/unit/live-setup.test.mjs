import assert from 'node:assert/strict';
import test from 'node:test';
import { LiveSetup, roomDiskOf, setupOf } from '../../dist/app/adapters/live/setup.js';
import { ago, AWAY_CHOICES, awaySaid, missedNote, MISSED_COUNTED, pausedNote, setupFinished, setupProgress, setupReminder, setupSteps, STEP_STATUS, STOP_SAID_FOR, stoppedNote, vaultOpens } from '../../dist/app/session/setup.js';
const NOW = 2000000000;
const DAY = 86400;
const model = { endpoint: 'http://127.0.0.1:11434/v1', configured: 'qwen3.5:9b', chosen: null, available: null, window: null, size: null, onCpu: null, other: null, switched: false };
const bare = { tier: 'file', keys: 0, codes: 0, codesUnconfirmed: false, lastBackup: null };
const keyed = { ...bare, tier: 'hardware_key', keys: 2, codes: 10 };
const step = (id, setup = bare, noKey = false, chosen = model) => setupSteps(chosen, setup, noKey, NOW).find(found => found.id === id);
test('a new install has what it needs left to do, in order', () => {
    const steps = setupSteps({ ...model, endpoint: null, configured: null }, bare, false, NOW);
    assert.deepEqual(steps.map(found => [found.id, found.status]), [['model', 'next'], ['vault', 'next'], ['backup', 'next']]);
    assert.equal(setupFinished(steps), false);
    assert.equal(setupProgress(steps), '0 of 3 done');
    assert.equal(steps[0].commands.length, 2, 'hosted or local');
    assert.match(steps[1].commands[0].command, /vault-keyring setup/u);
    assert.equal(steps[1].commands.length, 2, 'a security key, or an authenticator app');
    assert.match(steps[1].commands[1].command, /^sudo hatchling-broker vault-keyring enroll-totp$/u);
    assert.match(steps[1].commands[1].note, /Weaker than a security key: a stolen disk still opens the vault/u);
    assert.match(steps[2].commands[0].command, /hatchling-broker backup/u);
    assert.deepEqual(steps.map(found => found.optional), [false, true, false]);
});
test('no command in the checklist carries a secret, and each is run by hand', () => {
    const steps = setupSteps({ ...model, endpoint: null }, bare, false, NOW);
    for (const found of steps)
        for (const item of found.commands)
            assert.match(item.command, /^sudo hatchling-broker /u);
});
test('the model is done with a server and a name, the owner\'s choice first', () => {
    assert.equal(step('model', bare, false, { ...model, configured: null }).status, 'next');
    assert.equal(step('model', bare, false, { ...model, endpoint: null }).status, 'next');
    const done = step('model');
    assert.equal(done.status, 'done');
    assert.equal(done.said, 'Hatchling uses qwen3.5:9b, on this machine.');
    assert.deepEqual(done.commands, []);
    assert.match(step('model', bare, false, { ...model, chosen: 'gemma4:12b' }).said, /gemma4:12b/u);
    assert.match(step('model', bare, false, { ...model, endpoint: 'https://openrouter.ai/api/v1' }).said, /hosted at openrouter\.ai/u);
});
test('with no key, the vault is left to do until the owner says they have none', () => {
    const open = step('vault');
    assert.equal(open.status, 'next');
    assert.match(open.said, /Hatchling works without one/u);
    const skipped = step('vault', bare, true);
    assert.equal(skipped.status, 'skipped');
    assert.match(skipped.said, /Skipped/u);
    assert.equal(skipped.commands.length, 2, 'still there to take up');
    assert.equal(step('vault', { ...bare, tier: 'totp' }).status, 'done');
    assert.deepEqual(step('vault', { ...bare, tier: 'totp' }).commands, []);
});
test('the vault\'s keys and codes are said as they stand', () => {
    const two = step('vault', keyed);
    assert.equal(two.status, 'done');
    assert.equal(two.said, '2 security keys open your vault, any one of them, with 10 backup codes to fall back on.');
    assert.deepEqual(two.commands, []);
    const one = step('vault', { ...keyed, keys: 1, codes: 1 });
    assert.equal(one.status, 'done');
    assert.match(one.said, /One security key.*1 backup code to fall back on.*Add a spare/u);
    assert.equal(one.commands.length, 1);
    const unsaved = step('vault', { ...keyed, codesUnconfirmed: true });
    assert.equal(unsaved.status, 'next');
    assert.match(unsaved.said, /2 security keys open your vault.*never confirmed saved/u);
    const spent = step('vault', { ...keyed, keys: 1, codes: 0 });
    assert.equal(spent.status, 'next');
    assert.match(spent.said, /1 security key opens your vault.*no backup codes/u);
    assert.equal(step('vault', { ...keyed, keys: 1 }, true).status, 'done', 'a key beats having said there is none');
});
test('what opens the vault is said alike everywhere: the keys, and only backup codes that are there', () => {
    const cases = [
        [keyed, '2 security keys open your vault, with 10 backup codes to fall back on.'],
        [{ ...keyed, keys: 1, codes: 1 }, '1 security key opens your vault, with 1 backup code to fall back on.'],
        [{ ...keyed, codes: 0 }, '2 security keys open your vault, and no backup codes are left.'],
        [{ ...keyed, codes: 0, codesUnconfirmed: true }, '2 security keys open your vault, and no backup codes are left.'],
        [{ ...keyed, codesUnconfirmed: true }, '2 security keys open your vault, but your backup codes were never confirmed saved.'],
    ];
    for (const [setup, said] of cases) {
        assert.equal(vaultOpens(setup), said);
        if (step('vault', setup).status === 'next')
            assert.equal(step('vault', setup).said, `${said} Run setup again for a fresh set.`, 'as the checklist does');
    }
    // An app's codes come with a set of backup codes, so none is one that's spent; and why a stolen disk still opens the vault is said, in the checklist too.
    for (const codes of [0, 3])
        assert.equal(step('vault', { ...bare, tier: 'totp', codes }).said, vaultOpens({ ...bare, tier: 'totp', codes }));
    assert.equal(vaultOpens({ ...bare, tier: 'totp' }), 'A code from your authenticator app opens your vault, and no backup codes are left. What makes the app’s codes is on the same disk, so a stolen disk still opens it.');
    assert.match(vaultOpens({ ...bare, tier: 'totp', codes: 3 }), /opens your vault, with 3 backup codes to fall back on\. What makes the app’s codes/u);
    assert.match(vaultOpens(bare), /^None protects your vault.*a stolen disk opens it\.$/u);
});
test('a backup is done once there is one, and says when', () => {
    assert.equal(step('backup').status, 'next');
    const done = step('backup', { ...bare, lastBackup: NOW - 3 * DAY });
    assert.equal(done.status, 'done');
    assert.equal(done.said, 'Your last backup was made 3 days ago.');
    assert.equal(ago(NOW - 1, NOW), 'today');
    assert.equal(ago(NOW - DAY + 1, NOW), 'today');
    assert.equal(ago(NOW - DAY, NOW), 'yesterday');
    assert.equal(ago(NOW - 2 * DAY + 1, NOW), 'yesterday');
    assert.equal(ago(NOW - 2 * DAY, NOW), '2 days ago');
});
test('a Windows install points to the Start menu, and types what it must in PowerShell', () => {
    const steps = setupSteps(model, { ...bare, windowsSetup: true }, false, NOW);
    const vault = steps.find(found => found.id === 'vault');
    const backup = steps.find(found => found.id === 'backup');
    assert.deepEqual(vault.commands, [], 'no sudo: its account has none');
    assert.match(vault.said, /Open the Start menu and type Protect your vault\.$/);
    assert.deepEqual(backup.commands, []);
    assert.match(backup.said, /and type Make a backup\.$/);
    const unset = { ...model, endpoint: null };
    const first = setupSteps(unset, { ...bare, windowsSetup: true }, false, NOW)[0];
    assert.ok(first.commands.length > 0);
    assert.ok(first.commands.every(found => found.command.startsWith('wsl -d hatchling-wsl -u root -- hatchling-broker')), 'a model has no Start menu item');
    assert.ok(setupSteps(unset, bare, false, NOW)[0].commands.every(found => found.command.startsWith('sudo ')));
    const done = setupSteps(model, { ...bare, lastBackup: NOW, windowsSetup: true }, true, NOW);
    assert.equal(done.find(found => found.id === 'backup').said, 'Your last backup was made today.', 'done needs no directions');
});
test('skipping counts as dealt with, and finishes it', () => {
    const steps = setupSteps(model, { ...bare, lastBackup: NOW }, true, NOW);
    assert.equal(setupFinished(steps), true);
    assert.equal(setupProgress(steps), '3 of 3 done');
    const left = setupSteps(model, { ...bare, lastBackup: NOW }, false, NOW);
    assert.equal(setupFinished(left), false);
    assert.equal(setupProgress(left), '2 of 3 done');
    assert.equal(setupReminder(left).title, 'Finish setting up');
    assert.equal(setupReminder(left).note, `2 of 3 done. Next: ${left.find(found => found.status === 'next').title.toLowerCase()}.`);
    assert.equal(setupReminder(steps).title, 'You’re all set');
    assert.deepEqual(Object.keys(STEP_STATUS).sort(), ['done', 'next', 'skipped']);
});
class Client {
    connected = 'offline';
    listeners = [];
    replies = [];
    asked = [];
    connection() { return { kind: this.connected }; }
    subscribe(listener) { this.listeners.push(listener); return () => undefined; }
    request(id, action) { this.asked.push({ id, action }); return Promise.resolve(this.replies.shift()); }
    change(kind) {
        this.connected = kind;
        for (const listener of this.listeners)
            listener();
    }
}
const wire = { vault: { tier: 'hardware_key', keys: 1, codes: 9 } };
const answered = result => ({ kind: 'answered', result });
function live() {
    const client = new Client();
    let changes = 0;
    let serial = 0;
    let answered = 0;
    const port = new LiveSetup(client, () => { changes += 1; }, () => `id-${++serial}`, () => { answered += 1; });
    return { client, port, changes: () => changes, answered: () => answered };
}
const settle = () => new Promise(resolve => setTimeout(resolve, 0));
test('the broker\'s word, in the app\'s', () => {
    assert.deepEqual(setupOf(wire), { tier: 'hardware_key', keys: 1, codes: 9, codesUnconfirmed: false, lastBackup: null, windowsSetup: false, roomDisk: null, processLimitsOnly: false, keepRunning: null, stopped: null, paused: null, away: null });
    assert.deepEqual(setupOf({ vault: { ...wire.vault, codes_unconfirmed: true }, last_backup: 7, windows_setup: true }), { tier: 'hardware_key', keys: 1, codes: 9, codesUnconfirmed: true, lastBackup: 7, windowsSetup: true, roomDisk: null, processLimitsOnly: false, keepRunning: null, stopped: null, paused: null, away: null });
    assert.equal(setupOf({ ...wire, process_limits_only: true }).processLimitsOnly, true, 'rooms held by process limits alone are said');
    const kept = setupOf({ ...wire, keep_running: false, stopped: { from: 10, to: 70 } });
    assert.equal(kept.keepRunning, false, 'keeping Hatchling running is said as Windows said it');
    assert.deepEqual(kept.stopped, { from: 10, to: 70 }, 'and when it wasn\'t running');
});
test('the agent\'s computer, in the app\'s words: numbers and a fixed reason, and nothing made up', () => {
    const disk = { state: 'open', cap: 10, used: 2, free: 8, on_disk: 3, host_free: 90 };
    assert.deepEqual(setupOf({ ...wire, room_disk: disk }).roomDisk, { state: 'open', off: null, cap: 10, used: 2, free: 8, onDisk: 3, hostFree: 90 });
    assert.deepEqual(roomDiskOf({ state: 'off', off: 'not_here' }), { state: 'off', off: 'not_here', cap: null, used: null, free: null, onDisk: null, hostFree: null });
    assert.equal(setupOf({ ...wire, room_disk: null }).roomDisk, null, 'from a broker with none to say');
});
test('it reads each time the connection opens, and only then', async () => {
    const { client, port, changes } = live();
    assert.deepEqual(port.current(), { kind: 'unread' });
    client.replies.push(answered({ result: 'setup', setup: wire }), answered({ result: 'setup', setup: wire }));
    client.change('ready');
    await settle();
    assert.deepEqual(client.asked, [{ id: 'id-1', action: { action: 'read_setup' } }]);
    assert.equal(port.current().kind, 'read');
    assert.equal(port.current().setup.keys, 1);
    assert.equal(changes(), 1);
    client.change('ready');
    await settle();
    assert.equal(client.asked.length, 1, 'still the same connection');
    client.change('offline');
    client.change('ready');
    await settle();
    assert.equal(client.asked.length, 2, 'a new one');
});
test('what can\'t be read says so, and nothing is made up', async () => {
    const { client, port, changes } = live();
    client.replies.push({ kind: 'unsent', detail: 'Not connected.' });
    await port.refresh();
    assert.deepEqual(port.current(), { kind: 'failed', detail: 'Not connected.' });
    client.replies.push(answered({ result: 'refused', reason: 'unavailable' }));
    await port.refresh();
    assert.match(port.current().detail, /hatchling-broker doctor/u);
    assert.equal(port.current().refused, 'could-not', 'refused, but not for want of a permission');
    client.replies.push(answered({ result: 'model', model: {} }));
    await port.refresh();
    assert.match(port.current().detail, /something else/u);
    assert.equal(changes(), 3);
});
test('with no answer, what was read still stands', async () => {
    const { client, port, changes } = live();
    client.replies.push(answered({ result: 'setup', setup: wire }), { kind: 'unknown', detail: 'Gone.' });
    await port.refresh();
    await port.refresh();
    assert.equal(port.current().kind, 'read');
    assert.equal(changes(), 2);
});
test('a choice lasts in the browser, and for the page where the browser keeps nothing', () => {
    const held = new Map();
    globalThis.window = { localStorage: { getItem: key => held.get(key) ?? null, setItem: (key, value) => { held.set(key, value); } } };
    const { port, changes } = live();
    assert.equal(port.remembers('closed'), false);
    port.remember('closed');
    assert.equal(port.remembers('closed'), true);
    assert.equal(port.remembers('no-key'), false, 'each on its own');
    assert.deepEqual([...held.keys()], ['hatchling.setup.closed']);
    assert.equal(held.get('hatchling.setup.closed'), 'yes');
    assert.equal(live().port.remembers('closed'), true, 'a later visit');
    held.set('hatchling.setup.no-key', 'no');
    assert.equal(live().port.remembers('no-key'), false, 'only a yes counts');
    assert.equal(changes(), 0);
    const refuse = () => { throw new Error('denied'); };
    globalThis.window = { localStorage: { getItem: refuse, setItem: refuse } };
    const closed = live();
    assert.equal(closed.port.remembers('closed'), false);
    closed.port.remember('closed');
    assert.equal(closed.port.remembers('closed'), true, 'for this page');
    assert.equal(closed.changes(), 1);
    assert.equal(live().port.remembers('closed'), false, 'and no longer');
    delete globalThis.window;
});
test('on Windows, keeping Hatchling running is a step: done, or off as Setup left it, and never nagged', () => {
    const windows = { ...bare, lastBackup: NOW, windowsSetup: true };
    const ids = (setup) => setupSteps(model, setup, true, NOW).map(found => found.id);
    assert.deepEqual(ids({ ...windows, keepRunning: null }), ['model', 'vault', 'backup'], 'not said, no step');
    assert.deepEqual(ids({ ...bare, keepRunning: false }), ['model', 'vault', 'backup'], 'off Windows, no step');
    const on = setupSteps(model, { ...windows, keepRunning: true }, true, NOW)[3];
    assert.equal(on.id, 'running');
    assert.equal(on.status, 'done');
    assert.match(on.said, /wakes on time/);
    const off = setupSteps(model, { ...windows, keepRunning: false }, true, NOW);
    assert.equal(off[3].status, 'skipped', 'the owner chose it in Setup');
    assert.match(off[3].said, /only while it’s open/);
    assert.match(off[3].said, /run Hatchling Setup again/);
    assert.deepEqual(off[3].commands, []);
    assert.ok(setupFinished(off), 'off doesn\'t keep the checklist open');
});
test('a stop is said for a week after it ended, and not after', () => {
    const when = (seconds) => `t${seconds}`;
    const stopped = { from: NOW - 7200, to: NOW - 3600 };
    assert.equal(stoppedNote(stopped, NOW, when), `Hatchling wasn’t running from t${NOW - 7200} to t${NOW - 3600}, so anything scheduled for then didn’t run on time.`);
    assert.notEqual(stoppedNote({ from: 0, to: NOW - STOP_SAID_FOR }, NOW, when), null, 'a week to the second is still said');
    assert.equal(stoppedNote({ from: 0, to: NOW - STOP_SAID_FOR - 1 }, NOW, when), null);
    assert.equal(stoppedNote(null, NOW, when), null);
    assert.match(stoppedNote(stopped, NOW), /^Hatchling wasn’t running from .+ to .+, so/, 'the browser says the moments');
});
test('the owner\'s pause, in the app\'s words: since when and why, and none when it isn\'t paused (WO-070)', () => {
    assert.equal(setupOf(wire).paused, null);
    assert.deepEqual(setupOf({ ...wire, paused: { since: 70, by: 'owner' } }).paused, { since: 70, by: 'owner' });
    assert.deepEqual(setupOf({ ...wire, paused: { by: 'unreadable' } }).paused, { since: null, by: 'unreadable' });
    const when = seconds => `T${seconds}`;
    assert.equal(pausedNote(null, when), null);
    assert.deepEqual(pausedNote({ since: 70, by: 'owner' }, when), { title: 'Hatchling is paused', note: 'You paused it on T70. Schedules, follow-ups and background work wait until you resume, and so does the answer of a run that had just finished. Your chat still answers.' });
    assert.deepEqual(pausedNote({ since: 70, by: 'away' }, when), { title: 'Hatchling paused itself while you were away', note: 'It paused on T70, as nothing had come from you in this app or at its command line for as long as your setting says. Schedules you marked to keep running still run. Everything else waits until you resume: other schedules, follow-ups and background work. Your chat still answers.' });
    assert.match(pausedNote({ since: null, by: 'away' }, when).note, /^It paused, as nothing had come from you/u);
    assert.match(pausedNote({ since: null, by: 'unreadable' }, when).note, /^Its pause couldn’t be read, so it holds back as though paused\./u);
});
test('what was due while paused is said once the owner resumes, none of it run (WO-070)', () => {
    const when = seconds => `T${seconds}`;
    const name = id => (id === 'sch-1' ? '“tidy the inbox”' : 'Scheduled work');
    assert.equal(missedNote([], name, when), 'Nothing missed is left to list: none was due while Hatchling was paused, or it had already been resumed elsewhere, which listed them.');
    const said = missedNote([
        { scheduleId: 'sch-1', first: 60, count: 3, once: false },
        { scheduleId: 'sch-2', first: 90, count: 1, once: true },
        { scheduleId: 'sch-3', first: 120, count: 1, once: false },
        { scheduleId: 'sch-4', first: 150, count: MISSED_COUNTED, once: false },
    ], name, when);
    assert.equal(said, 'None of what was due while Hatchling was paused ran. “tidy the inbox” missed 3 runs, from T60. Scheduled work missed its one run, due T90. Scheduled work missed a run, from T120. Scheduled work missed 1000 or more runs, from T150. Repeating schedules run next from now.');
    assert.equal(missedNote([{ scheduleId: 'sch-2', first: 90, count: 1, once: true }], name, when), 'None of what was due while Hatchling was paused ran. Scheduled work missed its one run, due T90.', 'a one-shot alone runs on from nothing');
});
test('pausing and resuming ask the broker, say what came of it, and read what\'s set up again (WO-070)', async () => {
    const { client, port, changes, answered } = live();
    const setup = paused => answered_(paused);
    function answered_(paused) { return answered__({ result: 'setup', setup: { ...wire, paused } }); }
    function answered__(result) { return { kind: 'answered', result }; }
    client.replies.push(answered__({ result: 'paused', pause: { since: 70, by: 'owner' } }), setup({ since: 70, by: 'owner' }));
    assert.deepEqual(await port.pause(), { kind: 'paused' });
    assert.deepEqual(client.asked.map(asked => asked.action), [{ action: 'pause' }, { action: 'read_setup' }]);
    assert.deepEqual(port.current().setup.paused, { since: 70, by: 'owner' });
    assert.equal(answered(), 1, 'what a pause changes is read again');
    client.replies.push(answered__({ result: 'resumed', missed: [{ schedule_id: 'sch-1', first: 60, count: 2 }, { schedule_id: 'sch-2', first: 90, count: 1, once: true }] }), setup(null));
    assert.deepEqual(await port.resume(), { kind: 'resumed', missed: [{ scheduleId: 'sch-1', first: 60, count: 2, once: false }, { scheduleId: 'sch-2', first: 90, count: 1, once: true }] });
    assert.equal(port.current().setup.paused, null);
    assert.equal(changes(), 2);
    assert.equal(answered(), 2, 'and what a resume moved on');
    client.replies.push(answered__({ result: 'refused', reason: 'not_granted' }), setup(null));
    assert.match((await port.pause()).detail, /^Only you can pause Hatchling/u);
    client.replies.push(answered__({ result: 'refused', reason: 'unavailable' }), setup({ since: 70, by: 'owner' }));
    assert.match((await port.resume()).detail, /still paused, though some schedules may have moved on/u);
    client.replies.push(answered__({ result: 'refused', reason: 'not_connected' }), setup(null), answered__({ result: 'refused', reason: 'bad_request' }), setup(null));
    assert.match((await port.pause()).detail, /^Not connected to Hatchling, so it wasn’t asked\./u);
    assert.match((await port.resume()).detail, /^Hatchling didn’t understand the request/u);
    client.replies.push(answered__({ result: 'resumed', missed: [] }), setup(null));
    assert.deepEqual(await port.pause(), { kind: 'failed', detail: 'Hatchling answered with something else.' }, 'a resume answered to a pause');
    client.replies.push({ kind: 'unsent', detail: 'Not connected.' }, { kind: 'unsent', detail: 'Not connected.' });
    assert.deepEqual(await port.resume(), { kind: 'failed', detail: 'Not connected.' });
    assert.equal(answered(), 2, 'nothing done, nothing read again');
    client.replies.push({ kind: 'unknown', detail: 'It may still have been received.' }, setup(null));
    assert.deepEqual(await port.resume(), { kind: 'uncertain', detail: 'It may still have been received.' }, 'asked, with no answer, is not said as not done');
    assert.equal(answered(), 3, 'it may have been done, so it\'s read again');
});
test('the away setting, in the app\'s words: days or never, and none when scheduling is off (WO-070)', () => {
    assert.equal(setupOf(wire).away, null);
    assert.equal(setupOf({ ...wire, away: null }).away, null);
    assert.equal(setupOf({ ...wire, away: { days: 14 } }).away, 14);
    assert.equal(setupOf({ ...wire, away: 'never' }).away, 'never');
    assert.deepEqual(AWAY_CHOICES.map(awaySaid), ['After a day', 'After 3 days', 'After a week', 'After 2 weeks', 'After 30 days', 'After 90 days', 'Never']);
    assert.equal(awaySaid(28), 'After 4 weeks');
    assert.equal(awaySaid(35), 'After 35 days');
});
test('setting the away days asks the broker, says what came of it, and reads what\'s set up again (WO-070)', async () => {
    const { client, port, answered: reread } = live();
    const setup = away => answered({ result: 'setup', setup: { ...wire, away } });
    client.replies.push(answered({ result: 'away', after: { days: 30 } }), setup({ days: 30 }));
    assert.deepEqual(await port.setAway(30), { kind: 'set' });
    assert.deepEqual(client.asked.map(asked => asked.action), [{ action: 'set_away', after: { days: 30 } }, { action: 'read_setup' }]);
    assert.equal(port.current().setup.away, 30);
    client.replies.push(answered({ result: 'away', after: 'never' }), setup('never'));
    assert.deepEqual(await port.setAway('never'), { kind: 'set' });
    assert.deepEqual(client.asked[2].action, { action: 'set_away', after: 'never' });
    assert.equal(port.current().setup.away, 'never');
    for (const [reason, said] of [['not_granted', /^Only you can set when Hatchling pauses itself/u], ['unavailable', /^Hatchling couldn’t keep the setting/u], ['bad_request', /^Hatchling didn’t take that setting/u], ['not_connected', /^Not connected/u], ['too_big', /too long/u]]) {
        client.replies.push(answered({ result: 'refused', reason }), setup('never'));
        assert.match((await port.setAway(3)).detail, said, reason);
    }
    client.replies.push(answered({ result: 'paused', pause: { since: 1, by: 'owner' } }), setup('never'));
    assert.deepEqual(await port.setAway(3), { kind: 'uncertain', detail: 'Hatchling answered with something else.' }, 'an answer to another ask: what\'s set is read again, not assumed');
    client.replies.push({ kind: 'unsent', detail: 'Not connected.' }, { kind: 'unsent', detail: 'Not connected.' });
    assert.deepEqual(await port.setAway(3), { kind: 'failed', detail: 'Not connected.' });
    client.replies.push({ kind: 'unknown', detail: 'It may still have been received.' }, setup({ days: 3 }));
    assert.deepEqual(await port.setAway(3), { kind: 'uncertain', detail: 'It may still have been received.' });
    assert.equal(port.current().setup.away, 3, 'read again either way');
    assert.equal(reread(), 0, 'the setting changes nothing else to read');
});
