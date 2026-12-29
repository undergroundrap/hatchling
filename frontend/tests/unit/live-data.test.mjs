import assert from 'node:assert/strict';
import test from 'node:test';
import { KEEP_COMMANDS, KEY_COMMANDS, MODEL_COMMANDS, modelCommands, MORE_MODEL_COMMANDS, onWindows, RESET_COMMANDS } from '../../dist/app/session/data-commands.js';
test('every data command is root\'s, and each reset level is offered', () => {
    const all = [...KEEP_COMMANDS, ...RESET_COMMANDS, ...MODEL_COMMANDS, ...MORE_MODEL_COMMANDS, ...KEY_COMMANDS];
    assert.ok(all.every((item) => item.command.startsWith('sudo hatchling-broker ')));
    assert.deepEqual(RESET_COMMANDS.map((item) => item.command.split(' ').at(-1)), ['conversation', 'agent', 'everything']);
    // Each of them clears what the owner wrote in earlier conversations too (WO-081): the first two say so, and the last says it clears all of that.
    for (const item of RESET_COMMANDS.slice(0, 2))
        assert.match(item.note, /what you wrote in earlier conversations/u);
    assert.ok(all.every((item) => item.title.length > 0 && item.note.length > 0));
});
test('each provider, and a model here, can be set up beside the model in use', () => {
    assert.deepEqual(MORE_MODEL_COMMANDS.map((item) => onWindows(item).command), [
        'use-hosted openrouter --add',
        'use-hosted openai --add',
        'use-hosted anthropic --add',
        'use-local --model <name> --add',
    ].map((rest) => `wsl -d hatchling-wsl -u root -- hatchling-broker ${rest}`));
});
test('with no model set up, the first is offered; with one, more to switch between', () => {
    const read = (endpoint, configured, chosen) => modelCommands({ kind: 'read', model: { endpoint, configured, chosen } }).commands;
    assert.equal(read(null, 'a', null), MODEL_COMMANDS);
    assert.equal(read('http://localhost:11434/v1', null, null), MODEL_COMMANDS);
    assert.equal(read('http://localhost:11434/v1', null, 'a'), MORE_MODEL_COMMANDS);
    assert.equal(read('http://localhost:11434/v1', 'a', null), MORE_MODEL_COMMANDS);
    assert.equal(modelCommands(undefined).commands, MORE_MODEL_COMMANDS);
});
test('what each reset keeps is said', () => {
    const [, agent, everything] = RESET_COMMANDS;
    assert.match(agent.note, /security keys stay/u);
    assert.match(everything.note, /security keys aren.t changed/u);
    // Only erasing everything clears the owner's limits.
    assert.match(agent.note, /stay, and so do your usage limits/u);
    assert.match(everything.note, /erases your API keys, .*, your usage limits/u);
});
