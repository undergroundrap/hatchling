// A schedule's form on a live install (#612): opened with the schedule as it
// is, sent to be changed and never as a Command, and kept, with what was
// typed, unless the change was made. Over a minimal DOM that records
// listeners.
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
    dataset = {};
    constructor(tag) { super(); this.tagName = tag; }
    setAttribute(name, value) { this.attributes.set(name, value); }
    getAttribute(name) { return this.attributes.get(name) ?? null; }
    addEventListener(name, handler) { this.listeners.set(name, [...this.listeners.get(name) ?? [], handler]); }
    querySelector(selector) { return selector === 'button[type="submit"]' ? findAll(this, element => element.getAttribute('type') === 'submit')[0] ?? null : null; }
    querySelectorAll() { return []; }
    contains(other) { return this === other || this.childNodes.some(child => child instanceof FakeElement && child.contains(other)); }
    hasAttribute(name) { return this.attributes.has(name); }
    get id() { return this.getAttribute('id') ?? ''; }
    set id(value) { this.attributes.set('id', value); }
    focus() { focused.push(this.id); document.activeElement = this; }
    async fire(name) {
        for (const handler of this.listeners.get(name) ?? [])
            await handler({ preventDefault() { }, stopPropagation() { } });
    }
    replaceChildren(...nodes) { this.childNodes = nodes; }
    /** A dialog's own. */
    showModal() { }
    close() { }
    remove() { this.gone = true; }
    getBoundingClientRect() { return { left: 100, right: 300, top: 100, bottom: 300 }; }
    isConnected = true;
    scrollIntoView() { }
    /** A control's value: a select's is its chosen option's. */
    get value() { return this.typed ?? (this.tagName === 'select' ? this.childNodes.find(option => option.attributes.has('selected'))?.getAttribute('value') : this.getAttribute('value')) ?? ''; }
    set value(value) { this.typed = value; }
    get elements() { return Object.assign(findAll(this, element => CONTROLS.some(control => element instanceof control) || element.tagName === 'button'), { namedItem: name => named(this, name) ?? null }); }
    get textContent() { return text(this); }
    set textContent(value) { this.childNodes = [new FakeText(value)]; }
}
class HTMLInputElement extends FakeElement {
}
class HTMLTextAreaElement extends FakeElement {
}
class HTMLSelectElement extends FakeElement {
}
const CONTROLS = [HTMLInputElement, HTMLTextAreaElement, HTMLSelectElement];
Object.assign(globalThis, { HTMLElement: FakeElement, HTMLInputElement, HTMLTextAreaElement, HTMLSelectElement });
const made = tag => new ({ input: HTMLInputElement, textarea: HTMLTextAreaElement, select: HTMLSelectElement }[tag] ?? FakeElement)(tag);
const text = (node) => node instanceof FakeText ? node.data : node.childNodes.map(text).join('');
const findAll = (node, predicate, out = []) => {
    if (node instanceof FakeElement && predicate(node))
        out.push(node);
    for (const child of node.childNodes)
        findAll(child, predicate, out);
    return out;
};
const named = (form, name) => findAll(form, element => element.getAttribute('name') === name)[0];
const flush = () => new Promise(resolve => setImmediate(resolve));
let focused = [];
let drawn = new FakeElement('main');
globalThis.Node = FakeNode;
globalThis.requestAnimationFrame = () => 0;
globalThis.FormData = class {
    constructor(form) { this.form = form; }
    /** A control that's off isn't sent, as in a browser. */
    get(name) { const control = named(this.form, name); return control?.disabled === true ? null : control?.value ?? null; }
};
globalThis.document = {
    createElement: made, createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data), createDocumentFragment: () => new FakeElement('fragment'), querySelectorAll: () => [], activeElement: null, body: null,
    getElementById: id => findAll(drawn, element => element.getAttribute('id') === id)[0] ?? null,
};
const { composeWhen, createJob, readWhen, renderSchedule } = await import('../../dist/app/features/schedule/schedule.js');
const { DialogManager } = await import('../../dist/app/components/dialog.js');
const { ScheduleEdits } = await import('../../dist/app/adapters/live/schedule-edit.js');
const { openJobDetail, renderContextSchedules } = await import('../../dist/app/features/context/schedules.js');
const HERE = Intl.DateTimeFormat().resolvedOptions().timeZone;
const FORM = { kind: 'form', task: 'Check the disks', when: 'weekdays 08:00', zone: HERE, channel: 'local', channels: [{ id: 'local', label: 'This chat' }] };
const JOB = { id: 'sch-1', title: 'Check the disks', kind: 'time', schedule: 'Weekdays at 08:00', recurring: true, limit: 'May post in this chat', source: '', event: '', goalId: null, health: 'ok', lastRun: '—', nextRun: 'Tomorrow' };
/** The app live with one schedule, which the form is given as `editing`, and a change is answered with `edited`. */
function app({ editing = FORM, edited = { ok: true, message: 'Changed.' } } = {}) {
    focused = [];
    document.activeElement = null;
    const ctx = {
        changes: [], commands: [], toasts: [], dialogs: null, went: [], confirms: [], drawn: [], editing,
        state: { mode: 'live', jobs: [JOB], connectors: [] },
        ui: { scheduleFilter: 'all', feedPromptOpen: false },
        delivery: { connection: { kind: 'ready' } },
        render() { ctx.drawn.push(ctx.dialogs.shown.map(ref => ref.closed)); },
        navigate: (route) => ctx.went.push(route),
        toast: (message, error) => ctx.toasts.push([message, error === true]),
        run: (command) => { ctx.commands.push(command); return Promise.resolve({ ok: true, message: '' }); },
    };
    ctx.attention = { items: () => [] };
    ctx.save = () => Promise.resolve(edited);
    ctx.scheduleEdits = { editing: id => ctx.editing?.kind === 'form' ? { ...ctx.editing, save: change => { ctx.changes.push([id, change]); return ctx.save(); } } : ctx.editing };
    const shown = [];
    ctx.dialogs = {
        shown,
        open: (title, content) => { const ref = { title, content, closed: false, held: [], hold: on => { ref.held.push(on); }, close: () => { ref.closed = true; } }; shown.push(ref); drawn = content; return ref; },
        confirm: (title, description, action, options) => { ctx.confirms.push([title, description, options.label]); action(); },
    };
    return ctx;
}
const buttonNamed = (node, label) => findAll(node, element => element.tagName === 'button' && text(element) === label)[0];
/** Opens the form from the card's menu. */
function edit(ctx) {
    buttonNamed(renderSchedule(ctx), 'Edit schedule').fire('click');
    const ref = ctx.dialogs.shown.at(-1);
    return { ref, control: (name) => named(ref.content, name), type: async (name, value) => {
            const control = named(ref.content, name);
            control.value = value;
            const form = findAll(ref.content, element => element.tagName === 'form')[0];
            for (const around of findAll(form, element => element.childNodes.includes(control)))
                await around.fire('change');
            await form.fire('input');
        }, save: async () => { await findAll(ref.content, element => element.tagName === 'form')[0].fire('submit'); await flush(); } };
}
test('what the form is given of a timing is what it writes', () => {
    for (const [when, fields] of [['once 2026-11-04 08:00', { repeat: 'once', date: '2026-11-04', time: '08:00' }], ['every 7 minutes', { repeat: 'minutes', minutes: '7' }], ['daily 07:30', { repeat: 'daily', time: '07:30' }], ['weekdays 08:00', { repeat: 'weekdays', time: '08:00' }], ['weekly sun 23:05', { repeat: 'weekly', day: 'sun', time: '23:05' }], ['cron 0 8 1 * *', { repeat: 'cron', cron: '0 8 1 * *' }]]) {
        assert.deepEqual(readWhen(when), fields);
        assert.equal(composeWhen(fields.repeat, { date: '', time: '', minutes: '', day: '', cron: '', ...fields }).when, when);
    }
});
test('the form opens with the schedule as it is, and sends what was changed of it to be changed, never as a Command', async () => {
    const ctx = app();
    const { ref, control, type, save } = edit(ctx);
    assert.equal(ref.title, 'Edit schedule');
    assert.deepEqual([control('title').value, control('repeat').value, control('time').value], ['Check the disks', 'weekdays', '08:00']);
    assert.match(text(ref.content), /this browser's time zone\./u);
    assert.match(text(ref.content), /Where its results go: This chat\./u);
    assert.doesNotMatch(text(ref.content), /follow-up/u, 'there’s no other place to say it of');
    await type('time', '09:15');
    await save();
    assert.deepEqual(ctx.changes, [['sch-1', { task: 'Check the disks', when: 'weekdays 09:15', channel: 'local' }]]);
    assert.deepEqual(ctx.commands, []);
    // Work that repeats is approved again, as in the demo.
    assert.equal(ctx.confirms[0][2], 'Approve recurrence');
    assert.equal(ref.closed, true);
    assert.deepEqual(ctx.drawn, [[false]], 'the page is drawn before the form closes, so the keyboard goes to a card that stays');
    assert.deepEqual(ctx.toasts, [['Changed.', false]]);
});
test('its own time zone is named, its own minutes offered, and where its results go chosen from what there is', async () => {
    const zone = HERE === 'Asia/Tokyo' ? 'Europe/Paris' : 'Asia/Tokyo';
    const ctx = app({ editing: { ...FORM, when: 'every 7 minutes', zone, channels: [...FORM.channels, { id: 'signal', label: 'signal' }] } });
    const { ref, control, type, save } = edit(ctx);
    assert.match(text(ref.content), new RegExp(`Times are in ${zone}, the time zone it was made in\\.`, 'u'));
    assert.deepEqual(control('minutes').childNodes.map(option => text(option)), ['5 minutes', '10 minutes', '15 minutes', '30 minutes', '7 minutes']);
    assert.equal(control('minutes').value, '7');
    assert.deepEqual(control('channel').childNodes.map(option => text(option)), ['This chat', 'signal']);
    assert.match(text(ref.content), /A follow-up that a run of this has asked for already still goes where this went then\./u);
    await type('channel', 'signal');
    await save();
    assert.deepEqual(ctx.changes[0][1], { task: 'Check the disks', when: 'every 7 minutes', channel: 'signal' });
    assert.match(edit(app({ editing: { ...FORM, when: 'every 1 minutes' } })).ref.content.textContent, /1 minute(?!s)/u);
});
test('another repeat draws its own fields, with the keyboard where it was and what was typed kept', async () => {
    const { control, type } = edit(app());
    await type('title', 'Check them twice');
    const before = control('repeat');
    before.focus();
    await type('repeat', 'weekly');
    assert.notEqual(control('repeat'), before, 'the form was drawn anew');
    assert.equal(document.activeElement, control('repeat'));
    assert.equal(control('title').value, 'Check them twice');
    assert.equal(control('day').value, 'mon');
    assert.equal(control('time').value, '08:00');
});
test('a task of several lines keeps its lines', () => {
    const { control } = edit(app({ editing: { ...FORM, task: 'Check the disks\nthen the backups' } }));
    assert.equal(control('title').tagName, 'textarea');
    assert.equal(control('title').value, 'Check the disks\nthen the backups');
    assert.equal(edit(app()).control('title').tagName, 'input');
});
test('of a script’s schedule only the name can change, so that’s what the field is called (WO-079)', () => {
    const labels = editing => findAll(edit(app({ editing })).ref.content, element => element.tagName === 'label').map(text);
    assert.ok(labels({ ...FORM, isScript: true }).includes('Name'));
    assert.ok(!labels({ ...FORM, isScript: true }).some(label => label.startsWith('What should happen')));
    assert.ok(labels({ ...FORM, isScript: false }).includes('What should happen?'));
});
test('one not changed, or not known to be, keeps the form and what was typed, and is asked again with it', async () => {
    const ctx = app({ edited: { ok: false, message: 'A run of it is going now.' } });
    const { ref, control, type, save } = edit(ctx);
    await type('title', 'Check them');
    await save();
    assert.equal(ref.closed, false);
    // Over the page, the form hides the app's own notes: it says why itself.
    const said = findAll(ref.content, element => element.getAttribute('role') === 'alert')[0];
    assert.equal(said.hidden, false);
    assert.equal(text(said), 'A run of it is going now.');
    assert.deepEqual(ctx.toasts, []);
    assert.equal(control('title').value, 'Check them');
    assert.ok(buttonNamed(ref.content, 'Save and approve this recurrence'), 'ready to be tried again');
    ctx.save = () => Promise.resolve({ ok: true, message: 'Changed.' });
    await save();
    assert.deepEqual(ctx.changes.map(([, change]) => change.task), ['Check them', 'Check them']);
    assert.equal(ref.closed, true);
    assert.deepEqual(ctx.toasts, [['Changed.', false]]);
});
test('while it’s being saved the form stays, as it was sent, and a second press sends nothing', async () => {
    const ctx = app({ editing: { ...FORM, channels: [...FORM.channels, { id: 'signal', label: 'signal' }] } });
    let answer;
    ctx.save = () => new Promise(resolve => { answer = resolve; });
    const { ref, control, save } = edit(ctx);
    const form = findAll(ref.content, element => element.tagName === 'form')[0];
    const fixed = () => [control('title').readOnly, control('time').readOnly, control('repeat').disabled, control('channel').disabled, form.getAttribute('aria-busy')];
    await save();
    assert.deepEqual(ref.held, [true]);
    assert.deepEqual(fixed(), [true, true, true, true, 'true'], 'what’s typed now would be lost');
    assert.ok(buttonNamed(ref.content, 'Saving…'));
    await save();
    assert.equal(ctx.changes.length, 1);
    answer({ ok: false, message: 'A run of it is going now.' });
    await flush();
    assert.deepEqual(ref.held, [true, false]);
    assert.deepEqual(fixed(), [false, false, false, false, 'false']);
    assert.ok(buttonNamed(ref.content, 'Save and approve this recurrence'));
    await save();
    // What a second press found off is sent as it was.
    assert.deepEqual(ctx.changes[1][1], ctx.changes[0][1]);
    answer({ ok: true, message: 'Changed.' });
    await flush();
    assert.equal(ref.closed, true);
});
test('closed by the owner while it’s being saved, the form is there with what was typed when the answer says so', async () => {
    const ctx = app();
    const root = new FakeElement('div');
    root.querySelectorAll = () => root.childNodes.filter(dialog => !dialog.gone);
    const summary = { id: 'sch-1', kind: 'task', when: { every: 'cron', expr: '0 8 * * 1-5', tz: HERE }, channel: 'local', grants: [], next_due: 1790000000, task: 'Check the disks' };
    let answer;
    ctx.scheduleEdits = new ScheduleEdits({ grants: () => [{ grant: 'channel-send', channel: 'local' }], request: () => new Promise(resolve => { answer = outcome => resolve({ kind: 'answered', result: { result: 'schedule_change', outcome } }); }) }, { summaries: () => [summary], refresh: () => Promise.resolve() }, () => 'r1');
    ctx.dialogs = new DialogManager(root);
    // The approval, over the form, is a dialog of its own.
    const approve = () => buttonNamed(root, 'Approve recurrence').fire('click');
    buttonNamed(renderSchedule(ctx), 'Edit schedule').fire('click');
    const [dialog] = root.childNodes;
    drawn = dialog;
    const form = findAll(dialog, element => element.tagName === 'form')[0];
    named(form, 'title').value = 'Check the backups';
    await form.fire('submit');
    await approve();
    const leave = async () => {
        await findAll(dialog, element => element.getAttribute('aria-label') === 'Close Edit schedule')[0].fire('click');
        await dialog.fire('cancel');
        ctx.dialogs.closeAll();
    };
    await leave();
    assert.equal(dialog.gone, undefined);
    answer({ result: 'running' });
    await flush();
    assert.equal(dialog.gone, undefined);
    assert.match(text(dialog), /What you typed stays here: save it again/u);
    assert.equal(named(form, 'title').value, 'Check the backups');
    assert.deepEqual(ctx.toasts, []);
    await leave();
    assert.equal(dialog.gone, true, 'answered, it closes as any');
});
test('a task that says nothing is refused before the approval is asked, whatever lines it had', async () => {
    for (const task of ['Check the disks', 'Check the disks\nthen the backups']) {
        const ctx = app({ editing: { ...FORM, task } });
        const { ref, control, type, save } = edit(ctx);
        assert.equal(control('title').getAttribute('required'), '');
        await type('title', ' \n ');
        await save();
        assert.deepEqual([ctx.confirms, ctx.changes], [[], []]);
        assert.equal(text(findAll(ref.content, element => element.getAttribute('role') === 'alert')[0]), 'Write what should happen first.');
        assert.equal(focused.at(-1), 'field-title');
        await type('title', 'Check them');
        await save();
        assert.equal(ctx.changes.length, 1);
        assert.equal(findAll(ref.content, element => element.getAttribute('role') === 'alert')[0].hidden, true);
    }
});
test('a schedule’s menu and its row are known by the schedule, whatever it says', () => {
    const ctx = app();
    const summaries = () => findAll(renderSchedule(ctx), element => element.tagName === 'summary').map(element => element.getAttribute('id'));
    assert.deepEqual(summaries(), ['schedule-menu-sch-1']);
    ctx.state.jobs = [{ ...JOB, title: 'Check the backups' }];
    assert.deepEqual(summaries(), ['schedule-menu-sch-1']);
    assert.equal(findAll(renderContextSchedules(ctx), element => element.getAttribute('class')?.startsWith('context-job ') === true)[0].getAttribute('id'), 'schedule-row-sch-1');
});
test('one that can’t be changed offers no way to; one that waits says why; the Feed’s own is changed there', async () => {
    const none = app({ editing: undefined });
    none.editing = undefined;
    assert.equal(buttonNamed(renderSchedule(none), 'Edit schedule'), undefined);
    const waits = app({ editing: { kind: 'waits', why: 'A run of this waits for you.' } });
    buttonNamed(renderSchedule(waits), 'Edit schedule').fire('click');
    assert.deepEqual(waits.toasts, [['A run of this waits for you.', true]]);
    assert.equal(waits.dialogs.shown.length, 0);
    // Gone since the page was drawn.
    const gone = app();
    const page = renderSchedule(gone);
    gone.editing = undefined;
    buttonNamed(page, 'Edit schedule').fire('click');
    assert.match(gone.toasts[0][0], /can’t be changed any more/u);
    // Changed since the page was drawn: the form has it as it is now.
    const newer = app();
    const before = renderSchedule(newer);
    newer.editing = { ...FORM, task: 'Check the backups' };
    buttonNamed(before, 'Edit schedule').fire('click');
    assert.equal(named(newer.dialogs.shown[0].content, 'title').value, 'Check the backups');
    const feed = app({ editing: { kind: 'feed' } });
    buttonNamed(renderSchedule(feed), 'Change it on the Feed page').fire('click');
    assert.deepEqual([feed.went, feed.ui.feedPromptOpen], [['feed'], true]);
});
test('a schedule’s details lead to the same form, and the demo’s form is as it was', () => {
    const ctx = app();
    openJobDetail(ctx, 'sch-1');
    buttonNamed(ctx.dialogs.shown[0].content, 'Edit schedule').fire('click');
    assert.equal(ctx.dialogs.shown[0].closed, true);
    assert.equal(ctx.dialogs.shown[1].title, 'Edit schedule');
    const demo = app();
    demo.state.mode = 'scripted';
    demo.attention = undefined;
    demo.scheduleEdits = undefined;
    const { ref, save } = edit(demo);
    assert.doesNotMatch(text(ref.content), /Where its results go|time zone it was made in/u);
    return save().then(() => assert.equal(demo.commands[0].type, 'job.update'));
});
test('a new schedule is made as before', async () => {
    const ctx = app();
    createJob(ctx);
    const { content } = ctx.dialogs.shown[0];
    assert.doesNotMatch(text(content), /Where its results go/u);
    named(content, 'title').value = 'Stretch';
    await findAll(content, element => element.tagName === 'form')[0].fire('submit');
    assert.equal(ctx.commands[0].type, 'job.create');
    assert.deepEqual(ctx.changes, []);
});
