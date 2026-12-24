// The owner's pause in the app (WO-070), over a fake DOM and setup port:
// every page's note says Hatchling is paused, since when and why, with the
// switch to resume; Settings' switch pauses and resumes; what was due while
// paused is said once the owner resumes, none of it run.
import test from 'node:test';
import assert from 'node:assert/strict';
class FakeNode {
    childNodes = [];
    append(...nodes) { this.childNodes.push(...nodes); }
}
class FakeText extends FakeNode {
    constructor(data) { super(); this.data = data; }
}
class FakeElement extends FakeNode {
    attributes = new Map();
    listeners = new Map();
    classList = { toggle() { } };
    constructor(tag) { super(); this.tagName = tag; }
    setAttribute(name, value) { this.attributes.set(name, value); }
    removeAttribute(name) { this.attributes.delete(name); }
    getAttribute(name) { return this.attributes.get(name) ?? null; }
    addEventListener(name, handler) { this.listeners.set(name, handler); }
    fire(name) { return this.listeners.get(name)?.({ preventDefault() { } }); }
}
globalThis.Node = FakeNode;
/** What each select in the form holds: what was picked, else the option it came with. */
globalThis.FormData = class {
    constructor(form) { this.form = form; }
    get() { const [select] = all(this.form, 'select'); return select.value ?? all(select, 'option').find(option => option.getAttribute('selected') === '').getAttribute('value'); }
};
globalThis.document = { createElement: tag => new FakeElement(tag), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data), querySelectorAll: () => [], activeElement: null, body: null, getElementById: () => null };
const { pauseNote, pauseOf, pauseSwitch, pauseHatchling, resumeHatchling, setAway } = await import('../../dist/app/app/pause-note.js');
const { HIDDEN_TASK } = await import('../../dist/app/session/attention.js');
const { jobOf } = await import('../../dist/app/adapters/live/schedules.js');
const { keepRunningItem, keepsRunningNote } = await import('../../dist/app/features/schedule/schedule.js');
/** All the text under `node`. */
function text(node) {
    return node instanceof FakeText ? node.data : node.childNodes.map(text).join('');
}
/** Every element under `node` with `tag`. */
function all(node, tag) {
    const found = node.tagName === tag ? [node] : [];
    return found.concat(...node.childNodes.filter(child => child instanceof FakeElement).map(child => all(child, tag)));
}
const settle = () => new Promise(resolve => setTimeout(resolve, 0));
/** A setup port that answers as told, and what it was asked. */
function port(paused, outcomes = {}, away = null) {
    const asked = [];
    let state = { kind: 'read', setup: { paused, away } };
    return {
        asked,
        set(next) { state = next; },
        current: () => state,
        pause: async () => { asked.push('pause'); return outcomes.pause ?? { kind: 'paused' }; },
        resume: async () => { asked.push('resume'); return outcomes.resume ?? { kind: 'resumed', missed: [] }; },
        setAway: async (after) => { asked.push(after); return outcomes.away ?? { kind: 'set' }; },
    };
}
function context(setup, jobs = []) {
    const opened = [];
    let renders = 0;
    const state = { jobs };
    return {
        setup, state, opened, renders: () => renders,
        dialogs: { open: (title, body) => { opened.push({ title, said: text(body) }); } },
        render: () => { renders += 1; },
    };
}
test('no note while Hatchling isn\'t paused, before it\'s been read, or with nothing to read it from', () => {
    assert.equal(pauseNote(context(port(null))), null);
    const unread = port(null);
    unread.set({ kind: 'unread' });
    assert.equal(pauseNote(context(unread)), null);
    assert.equal(pauseOf(context(unread)), null);
    assert.equal(pauseNote(context(undefined)), null);
});
test('paused, every page\'s note says so, why, and resumes from its button', async () => {
    const setup = port({ since: null, by: 'unreadable' });
    const ctx = context(setup);
    const note = pauseNote(ctx);
    assert.equal(note.getAttribute('role'), 'status');
    assert.match(text(note), /^Hatchling is paused.*Its pause couldn’t be read.*Your chat still answers\./u);
    const [resume] = all(note, 'button');
    assert.equal(text(resume), 'Resume');
    resume.fire('click');
    await settle();
    assert.deepEqual(setup.asked, ['resume']);
    assert.deepEqual(ctx.opened, [{ title: 'Hatchling is running again', said: 'Nothing missed is left to list: none was due while Hatchling was paused, or it had already been resumed elsewhere, which listed them.' }]);
    assert.equal(ctx.renders(), 1);
});
test('what was due while paused is named as the owner knew it, before the resume removes a one-shot', async () => {
    const missed = [{ scheduleId: 'sch-1', first: 60, count: 2, once: false }, { scheduleId: 'sch-2', first: 60, count: 1, once: true }, { scheduleId: 'sch-3', first: 60, count: 1, once: false }];
    const setup = port({ since: 60, by: 'owner' }, { resume: { kind: 'resumed', missed } });
    const hidden = jobOf({ id: 'sch-2', task: null, when: { every: 'once', at: '2026-12-13T08:00', tz: 'UTC' }, grants: [], next_due: 60 });
    assert.equal(hidden.title, HIDDEN_TASK);
    const jobs = [{ id: 'sch-1', title: 'Scheduled work report' }, hidden];
    const ctx = context(setup, jobs);
    const resuming = resumeHatchling(ctx);
    jobs.length = 0;
    await resuming;
    const [said] = ctx.opened;
    assert.match(said.said, /“Scheduled work report” missed 2 runs, from .*\. Scheduled work missed its one run, due .*\. Scheduled work missed a run, from /u);
});
test('a pause or resume that didn\'t take is said; one that did says nothing more', async () => {
    const failing = port(null, { pause: { kind: 'failed', detail: 'Only you can pause Hatchling.' }, resume: { kind: 'failed', detail: 'Still paused.' } });
    const ctx = context(failing);
    await pauseHatchling(ctx);
    await resumeHatchling(ctx);
    assert.deepEqual(ctx.opened, [{ title: 'Hatchling isn’t paused', said: 'Only you can pause Hatchling.' }, { title: 'Hatchling is still paused', said: 'Still paused.' }]);
    const quiet = context(port(null));
    await pauseHatchling(quiet);
    assert.deepEqual(quiet.opened, []);
    assert.equal(quiet.renders(), 1);
    const none = context(undefined);
    await pauseHatchling(none);
    await resumeHatchling(none);
    assert.equal(none.renders(), 0, 'nothing to ask');
});
test('Settings\' switch shows the pause as read, pauses and resumes, and waits until it\'s read', async () => {
    const setup = port(null);
    const ctx = context(setup);
    let refreshed = 0;
    const off = pauseSwitch(ctx, () => { refreshed += 1; });
    assert.match(text(off), /^PausePause everything that runs without you/u);
    const [input] = all(off, 'input');
    assert.equal(input.getAttribute('checked'), null);
    input.checked = true;
    input.fire('change');
    await settle();
    assert.deepEqual(setup.asked, ['pause']);
    assert.equal(refreshed, 1);
    setup.set({ kind: 'read', setup: { paused: { since: 60, by: 'owner' } } });
    const [on] = all(pauseSwitch(ctx, () => { refreshed += 1; }), 'input');
    assert.equal(on.getAttribute('checked'), '');
    on.checked = false;
    on.fire('change');
    await settle();
    assert.deepEqual(setup.asked, ['pause', 'resume']);
    assert.equal(refreshed, 2);
    setup.set({ kind: 'unread' });
    const reading = pauseSwitch(ctx, () => undefined);
    assert.equal(all(reading, 'input').length, 0);
    assert.match(text(reading), /Reading whether Hatchling is paused/u);
    assert.match(text(pauseSwitch(context(undefined), () => undefined)), /Reading whether Hatchling is paused/u);
});
test('when what\'s set up can\'t be read, Settings says so and still pauses and resumes', async () => {
    const setup = port(null);
    setup.set({ kind: 'failed', detail: 'Hatchling couldn’t say what’s set up.' });
    const ctx = context(setup);
    let refreshed = 0;
    const failed = pauseSwitch(ctx, () => { refreshed += 1; });
    assert.equal(all(failed, 'input').length, 0, 'no switch shows a state it couldn\'t read');
    assert.match(text(failed), /Hatchling couldn’t say whether it’s paused.*Hatchling couldn’t say what’s set up\. Schedules, follow-ups/u);
    const [pause, resume] = all(failed, 'button');
    assert.deepEqual([text(pause), text(resume)], ['Pause', 'Resume']);
    pause.fire('click');
    await settle();
    resume.fire('click');
    await settle();
    assert.deepEqual(setup.asked, ['pause', 'resume']);
    assert.equal(refreshed, 2);
});
test('a second click while asking asks nothing more, and says nothing twice', async () => {
    let release;
    const asked = [];
    const setup = { current: () => ({ kind: 'read', setup: { paused: { since: 60, by: 'owner' } } }), pause: async () => { asked.push('pause'); return { kind: 'paused' }; }, resume: () => { asked.push('resume'); return asked.length === 1 ? new Promise(resolve => { release = resolve; }) : Promise.resolve({ kind: 'resumed', missed: [] }); } };
    const ctx = context(setup);
    const first = resumeHatchling(ctx);
    await resumeHatchling(ctx);
    await pauseHatchling(ctx);
    assert.deepEqual(asked, ['resume'], 'one at a time');
    release({ kind: 'resumed', missed: [] });
    await first;
    assert.equal(ctx.opened.length, 1);
    assert.equal(ctx.renders(), 1);
    await resumeHatchling(ctx);
    assert.deepEqual(asked, ['resume', 'resume'], 'asked again once answered');
    const failing = { ...setup, resume: async () => { throw new Error('gone'); } };
    await assert.rejects(resumeHatchling(context(failing)));
    await resumeHatchling(context(failing)).catch(() => undefined);
    assert.equal(asked.length, 2);
    const after = { ...setup, resume: async () => { asked.push('again'); return { kind: 'resumed', missed: [] }; } };
    await resumeHatchling(context(after));
    assert.deepEqual(asked.slice(-1), ['again'], 'a port whose ask threw isn\'t left asking');
});
test('asked with no answer, it\'s said as not confirmed, never as not done', async () => {
    const unsure = { kind: 'uncertain', detail: 'The connection closed before Hatchling answered.' };
    const ctx = context(port(null, { pause: unsure, resume: unsure }));
    await pauseHatchling(ctx);
    await resumeHatchling(ctx);
    assert.deepEqual(ctx.opened.map(opened => opened.title), ['Not confirmed', 'Not confirmed']);
    assert.match(ctx.opened[0].said, /^The connection closed before Hatchling answered\. Whether Hatchling is paused shows here once it’s read again\.$/u);
    assert.match(ctx.opened[1].said, /Whether Hatchling is still paused shows here.*If it resumed, what it missed came only in its answer, and none of it ran\./u);
});
test('Settings offers when Hatchling pauses itself while the owner is away, and sets what they choose (WO-070)', async () => {
    const setup = port(null, {}, 14);
    const ctx = context(setup);
    let refreshed = 0;
    const shown = pauseSwitch(ctx, () => { refreshed += 1; });
    assert.match(text(shown), /Pause by itself when I’ve been away/u);
    assert.match(text(shown), /Reading a page doesn’t, nor does a channel’s message/u);
    const [select] = all(shown, 'select'), [form] = all(shown, 'form');
    const options = all(select, 'option');
    assert.deepEqual(options.map(option => option.getAttribute('value')), ['1', '3', '7', '14', '30', '90', 'never']);
    assert.deepEqual(options.filter(option => option.getAttribute('selected') === '').map(option => option.getAttribute('value')), ['14']);
    assert.equal(select.getAttribute('aria-describedby'), 'away-after-says');
    assert.equal(all(shown, 'p').find(p => p.getAttribute('id') === 'away-after-says') !== undefined, true, 'what counts is what the choice is described by');
    // Picking saves nothing: stepping through the choices by keyboard sets none of them.
    select.value = '1';
    form.fire('input');
    select.value = 'never';
    form.fire('input');
    await settle();
    assert.deepEqual(setup.asked, []);
    const save = all(shown, 'button').find(found => text(found) === 'Save');
    select.value = '30';
    assert.equal(save.getAttribute('type'), 'submit');
    form.fire('submit');
    form.fire('submit');
    await settle();
    assert.deepEqual(setup.asked, [30], 'a second save while one is in flight asks nothing');
    select.value = 'never';
    form.fire('submit');
    await settle();
    assert.deepEqual(setup.asked, [30, 'never']);
    assert.equal(refreshed, 2);
    // Days set at the command line are offered in their place among the rest.
    const odd = all(pauseSwitch(context(port(null, {}, 10)), () => undefined), 'option').map(option => option.getAttribute('value'));
    assert.deepEqual(odd, ['1', '3', '7', '10', '14', '30', '90', 'never']);
    // With scheduling off there's no setting to offer.
    assert.equal(all(pauseSwitch(context(port(null)), () => undefined), 'select').length, 0);
});
test('an away setting that didn\'t take is said, and one that may have is said as unconfirmed (WO-070)', async () => {
    const failed = context(port(null, { away: { kind: 'failed', detail: 'Scheduling is off.' } }, 14));
    assert.equal(await setAway(failed, 3), false);
    assert.deepEqual(failed.opened, [{ title: 'The setting didn’t change', said: 'Scheduling is off.' }]);
    const unsure = context(port(null, { away: { kind: 'uncertain', detail: 'No answer.' } }, 14));
    assert.equal(await setAway(unsure, 3), false);
    assert.equal(unsure.opened[0].title, 'Not confirmed');
    assert.equal(unsure.opened[0].said, 'No answer. Settings shows the setting as Hatchling has it now.');
    const done = context(port(null, {}, 14));
    assert.equal(await setAway(done, 3), true);
    assert.deepEqual(done.opened, []);
    assert.equal(done.renders(), 1);
    assert.equal(await setAway(context(undefined), 3), false);
});
test('a schedule card offers to keep it running while the owner is away, or to pause it, and only for one they can mark (WO-070)', async () => {
    const marked = new Map([['sch-mine', false], ['sch-kept', true]]);
    const asked = [];
    const attention = {
        items: () => [],
        act: async () => ({ ok: true, message: '' }),
        keepsRunning: id => marked.get(id),
        keepRunning: async (id, on) => { asked.push([id, on]); return on ? { ok: true, message: 'Kept.' } : { ok: false, message: 'Gone.' }; },
    };
    const toasts = [];
    const ctx = { ...context(port(null)), attention, toast: (message, error) => { toasts.push([message, error]); } };
    const [keep] = keepRunningItem(ctx, 'sch-mine');
    assert.deepEqual([keep.label, keep.icon], ['Keep running while I’m away', 'play']);
    keep.action();
    await settle();
    const [pause] = keepRunningItem(ctx, 'sch-kept');
    assert.deepEqual([pause.label, pause.icon], ['Pause it with everything else while I’m away', 'pause']);
    pause.action();
    await settle();
    assert.deepEqual(asked, [['sch-mine', true], ['sch-kept', false]]);
    assert.deepEqual(toasts, [['Kept.', false], ['Gone.', true]]);
    assert.equal(ctx.renders(), 2);
    assert.deepEqual(keepRunningItem(ctx, 'sch-agents'), [], 'one whose task the owner didn\'t write');
    assert.deepEqual(keepRunningItem({ ...ctx, attention: { items: () => [], act: attention.act } }, 'sch-mine'), [], 'a port that can\'t mark');
    assert.deepEqual(keepRunningItem({ ...ctx, attention: undefined }, 'sch-mine'), []);
    assert.equal(text(keepsRunningNote(ctx, 'sch-kept')), 'Keeps running while Hatchling is paused for your being away.');
    assert.equal(keepsRunningNote(ctx, 'sch-mine'), null);
    assert.equal(keepsRunningNote(ctx, 'sch-agents'), null);
    assert.equal(keepsRunningNote({ ...ctx, attention: undefined }, 'sch-kept'), null);
});
test('paused while the owner was away, Settings says what still runs, and pauses everything or resumes (WO-070)', async () => {
    const setup = port({ since: 60, by: 'away' }, {}, 14);
    let refreshed = 0;
    const shown = pauseSwitch(context(setup), () => { refreshed += 1; });
    assert.match(text(shown), /^PausePaused while you were awayHatchling paused itself while you were away\. Schedules you marked to keep running still run; everything else waits\. Pause everything to hold those too\./u);
    assert.equal(all(shown, 'input').length, 0, 'no switch that reads as already all paused');
    const buttons = all(shown, 'button');
    buttons.find(found => text(found) === 'Pause everything').fire('click');
    await settle();
    buttons.find(found => text(found) === 'Resume').fire('click');
    await settle();
    assert.deepEqual(setup.asked, ['pause', 'resume']);
    assert.equal(refreshed, 2);
    // The owner's own pause reads as the switch, on.
    const [on] = all(pauseSwitch(context(port({ since: 60, by: 'owner' }, {}, 14)), () => undefined), 'input');
    assert.equal(on.getAttribute('checked'), '');
});
