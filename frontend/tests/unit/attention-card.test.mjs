// What's on hold, under Needs you on the Schedule tab: a schedule's card says
// when it was due, and one for work that starts on an event says no time, as
// it's never due (#1293). Over a minimal DOM.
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
    dataset = {};
    attributes = new Map();
    listeners = new Map();
    classList = { add() { }, remove() { }, toggle() { }, contains: () => false };
    get children() { return this.childNodes.filter(node => node instanceof FakeElement); }
    constructor(tag) { super(); this.tagName = tag; }
    setAttribute(name, value) { this.attributes.set(name, value); }
    addEventListener(name, handler) { this.listeners.set(name, handler); }
    set textContent(value) { this.childNodes = [new FakeText(value)]; }
}
globalThis.Node = FakeNode;
globalThis.document = { createElement: tag => new FakeElement(tag), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data), querySelectorAll: () => [] };
const { attentionSection, renderContextSchedules } = await import('../../dist/app/features/context/schedules.js');
const { SCHEDULES_LIST } = await import('../../dist/app/session/attention.js');
const { renderSchedule } = await import('../../dist/app/features/schedule/schedule.js');
const text = node => node instanceof FakeText ? node.data : node.childNodes.map(text).join(' ');
const item = (id, when, actions) => ({ id, title: `About ${id}`, detail: 'Why it waits.', when, result: null, actions });
const section = items => attentionSection({ attention: { items: () => items } }, 'page');
test('a card on hold says when it was due, unless it starts on an event', () => {
    const due = text(section([item('held:sch-1', 'Mon 08:00', ['retry', 'resolve'])]));
    assert.match(due, /About held:sch-1/u);
    assert.match(due, /Due Mon 08:00/u);
    assert.match(due, /Run again/u);
    const event = text(section([item('hook:hk-1', '', ['resolve'])]));
    assert.match(event, /About hook:hk-1/u);
    assert.match(event, /Mark resolved/u);
    assert.doesNotMatch(event, /Due|Run again/u);
    assert.equal(section([]), null);
    // What can't be read is said, with nothing to press.
    const unread = text(section([item('unread:hooks', '', [])]));
    assert.match(unread, /About unread:hooks/u);
    assert.doesNotMatch(unread, /Due|Run again|Mark resolved|Dismiss/u);
});
test('a list that couldn’t be read is named, on the Schedule page and beside the chat; the schedules’ own is said once', () => {
    const live = more => ({ attention: { items: () => [], missing: () => ['the results kept for you'], ...more }, delivery: { connection: { kind: 'ready', detail: '' } }, state: { mode: 'live', jobs: [] }, ui: { scheduleFilter: 'all' } });
    const says = /Hatchling couldn’t read the results kept for you just now, so something there may need you too\./u;
    for (const render of [renderContextSchedules, renderSchedule]) {
        assert.match(text(render(live({ listed: () => 'read' }))), says);
        assert.doesNotMatch(text(render(live({ listed: () => 'failed', missing: () => [SCHEDULES_LIST] }))), /something there may need you/u);
        assert.match(text(render(live({ listed: () => 'failed', items: () => [item('unread:schedules', '', [])] }))), says, 'what else couldn’t be read is said beside it');
        assert.doesNotMatch(text(render(live({ missing: () => [] }))), /something there may need you/u);
    }
});
test('that there is no scheduled work is said only when nothing needs the owner', () => {
    const live = items => ({ attention: { items: () => items }, delivery: { connection: { kind: 'ready', detail: '' } }, state: { mode: 'live', jobs: [] }, ui: { scheduleFilter: 'all' } });
    for (const [render, none] of [[renderContextSchedules, /No scheduled work yet/u], [renderSchedule, /Nothing’s scheduled yet/u]]) {
        assert.match(text(render(live([]))), none);
        const held = text(render(live([item('hook:hk-1', '', ['resolve'])])));
        assert.match(held, /About hook:hk-1/u);
        assert.doesNotMatch(held, none);
    }
});
