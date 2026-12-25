// The composer's model chip (#766): what it says, what its menu offers, and
// what each row sends.
import test from 'node:test';
import assert from 'node:assert/strict';
const { chipLabel, chipTitle, chipChoices, modelChip } = await import('../../dist/app/features/chat/model-chip.js');
const { ScriptedModel, SAMPLE_MODEL } = await import('../../dist/app/adapters/scripted-model.js');
const LOCAL = { label: 'first', endpoint: 'http://localhost:11434/v1', name: 'gemma4:12b' };
const HOSTED = { label: 'router', endpoint: 'https://openrouter.ai/api/v1', name: 'a/b' };
const MODEL = { endpoint: LOCAL.endpoint, configured: 'gemma4:12b', chosen: null, available: ['gemma4:12b', 'qwen3.5:9b'], window: null, size: null, onCpu: null, other: HOSTED, switched: false, servers: [LOCAL, HOSTED], server: 'first', reasoningConfigured: 'provider-default', reasoningChosen: null };
/** The menu for `model`, over a port that records what it's sent; the owner answers each ask with `yes`. */
function chip(model, yes = true) {
    const sent = [];
    const asked = [];
    const toasts = [];
    const opened = [];
    let drawn = 0;
    const done = what => { sent.push(what); return Promise.resolve({ ok: what[1] !== 'refused', message: 'Said.' }); };
    const port = { current: () => ({ kind: 'read', model }), check: () => Promise.resolve(port.current()), settling: () => () => { }, choose: (name, shown) => done(['choose', name, shown.server, shown.endpoint]), switchServer: (server, endpoint) => done(['switch', server, endpoint]), chooseReasoning: (level, shown) => done(['think', level, shown.server, shown.endpoint]) };
    const ctx = { toast: (message, failed) => toasts.push([message, failed]), render: () => { drawn++; }, openSettings: tab => opened.push(tab), dialogs: { confirm: (title, _description, confirmed, options) => {
                asked.push([title, options.label]);
                if (yes)
                    confirmed();
            } } };
    const rows = chipChoices(ctx, port, model, model.chosen ?? model.configured);
    return { rows, press: label => rows.find(row => row.label === label).action(), sent, asked, toasts, opened, drawn: () => drawn };
}
const settle = () => new Promise(resolve => setImmediate(resolve));
const labels = rows => rows.map(row => row.label);
const under = (rows, heading) => {
    const start = rows.findIndex(row => row.heading === heading);
    const rest = rows.slice(start + 1).findIndex(row => row.separatorBefore);
    return start < 0 ? [] : rows.slice(start, start + 1 + rest);
};
test('the chip says the model, and how hard it thinks when that is set', () => {
    const said = (configured, chosen) => chipLabel({ ...MODEL, reasoningConfigured: configured, reasoningChosen: chosen }, 'm');
    assert.equal(said('provider-default', null), 'm');
    assert.equal(said('high', null), 'm · high');
    assert.equal(said('high', 'provider-default'), 'm', 'the owner’s choice is over the operator’s');
    assert.equal(said('high', 'disabled'), 'm · thinking off');
    assert.equal(said('provider-default', 'xhigh'), 'm · extra high');
    assert.equal(said('provider-default', 'max'), 'm · max');
});
test('pointed at, it says where the next message goes, and which model answered last when it was another', () => {
    assert.equal(chipTitle(MODEL, 'gemma4:12b', null), 'Your next message goes to gemma4:12b, on this machine.');
    assert.equal(chipTitle(MODEL, 'gemma4:12b', 'gemma4:12b'), 'Your next message goes to gemma4:12b, on this machine.');
    assert.equal(chipTitle({ ...MODEL, endpoint: HOSTED.endpoint }, 'a/b', 'gemma4:12b'), 'Your next message goes to a/b, hosted at openrouter.ai. The last answer was gemma4:12b’s.');
});
test('it lists the server’s models with the one in use checked, and a choice is kept', async () => {
    const menu = chip(MODEL);
    const models = under(menu.rows, 'Model');
    assert.deepEqual(models.map(row => [row.label, row.checked]), [['gemma4:12b', true], ['qwen3.5:9b', false]]);
    menu.press('gemma4:12b');
    assert.deepEqual(menu.sent, [], 'the one in use is already chosen');
    menu.press('qwen3.5:9b');
    await settle();
    assert.deepEqual(menu.sent, [['choose', 'qwen3.5:9b', 'first', LOCAL.endpoint]], 'for the server the menu shows');
    assert.deepEqual(menu.toasts, [['Said.', false]]);
    assert.equal(menu.drawn(), 1);
    const back = chip({ ...MODEL, chosen: 'qwen3.5:9b' });
    back.press('gemma4:12b');
    await settle();
    assert.deepEqual(back.sent, [['choose', null, 'first', LOCAL.endpoint]], 'the installed model is gone back to');
});
test('a model its server doesn’t list, or a server that lists none, still shows the one in use', () => {
    assert.deepEqual(labels(under(chip({ ...MODEL, chosen: 'mine' }).rows, 'Model')), ['mine', 'gemma4:12b', 'qwen3.5:9b']);
    assert.deepEqual(labels(under(chip({ ...MODEL, available: null }).rows, 'Model')), ['gemma4:12b']);
});
test('another server is asked about first, and no sends nothing', async () => {
    const row = 'a/b, hosted at openrouter.ai';
    const no = chip(MODEL, false);
    assert.deepEqual(under(no.rows, 'Switch to').map(each => [each.label, each.icon, each.checked]), [[row, 'globe', undefined]]);
    no.press(row);
    assert.deepEqual(no.asked, [['Send your words to openrouter.ai?', 'Switch']]);
    assert.deepEqual(no.sent, []);
    const yes = chip(MODEL);
    yes.press(row);
    await settle();
    assert.deepEqual(yes.sent, [['switch', 'router', HOSTED.endpoint]], 'to where the owner was told, and only there');
    const home = chip({ ...MODEL, server: 'router', endpoint: HOSTED.endpoint, configured: 'a/b', available: null });
    assert.deepEqual(under(home.rows, 'Switch to').map(each => [each.label, each.icon]), [['gemma4:12b, on this machine', 'laptop']]);
    assert.deepEqual(labels(chip({ ...MODEL, servers: [], server: null }).rows).filter(label => label.includes('hosted')), []);
});
test('it offers five levels of thinking, and the one in use when it’s another', async () => {
    const levels = model => under(chip(model).rows, 'Thinking').map(row => row.checked ? `${row.label} *` : row.label);
    assert.deepEqual(levels(MODEL), ['Default (the model decides) *', 'Off', 'Low', 'Medium', 'High']);
    assert.deepEqual(levels({ ...MODEL, reasoningChosen: 'max' }), ['Default (the model decides)', 'Off', 'Low', 'Medium', 'High', 'The most *']);
    assert.deepEqual(levels({ ...MODEL, endpoint: null }), [], 'with no server there’s nothing to ask');
    const menu = chip({ ...MODEL, reasoningConfigured: 'low', reasoningChosen: 'high' });
    menu.press('High');
    assert.deepEqual(menu.sent, []);
    menu.press('Medium');
    await settle();
    menu.press('Low');
    await settle();
    assert.deepEqual(menu.sent, [['think', 'medium', 'first', LOCAL.endpoint], ['think', null, 'first', LOCAL.endpoint]], 'the operator’s own setting is gone back to');
});
test('a refusal is said as one, and Settings has the rest', async () => {
    const menu = chip({ ...MODEL, available: ['gemma4:12b', 'refused'] });
    menu.press('refused');
    await settle();
    assert.deepEqual(menu.toasts, [['Said.', true]]);
    assert.equal(menu.rows.at(-1).label, 'Model settings');
    menu.press('Model settings');
    assert.deepEqual(menu.opened, ['general']);
});
test('before the model is read, or with none set, there’s no chip but the model that answered', () => {
    const current = state => ({ model: { current: () => state } });
    for (const ctx of [{ model: undefined }, current({ kind: 'unread' }), current({ kind: 'failed', detail: '' }), current({ kind: 'read', model: { ...MODEL, configured: null } })])
        assert.equal(modelChip(ctx, null), null);
});
test('the preview’s model changes as it’s asked to', async () => {
    const port = new ScriptedModel();
    const now = () => port.current().model;
    await port.refresh();
    assert.deepEqual(now(), SAMPLE_MODEL);
    assert.deepEqual(await port.check(), port.current());
    await port.chooseReasoning('high', now());
    assert.equal(now().reasoningChosen, 'high');
    await port.choose('qwen3.5:9b', now());
    assert.deepEqual([now().chosen, now().reasoningChosen], ['qwen3.5:9b', null]);
    const result = await port.switchServer('openrouter', null);
    assert.match(result.message, /local preview/);
    assert.deepEqual([now().configured, now().server, now().available, now().switched], ['sample/hosted-model', 'openrouter', null, true]);
    await port.switchServer('first', null);
    assert.deepEqual(now(), SAMPLE_MODEL);
});
