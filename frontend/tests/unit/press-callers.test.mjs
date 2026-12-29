// Whatever starts by itself, and not by the owner's hand, can draw a page under
// something that's held down, and the press is lost (#1462). Each that hears of
// something or goes by the time is here, with how it doesn't. A new one has to
// be looked at, and added. A late answer to a request (`.then`) isn't seen.
import test from 'node:test';
import assert from 'node:assert/strict';
import ts from 'typescript';
import { readFileSync, readdirSync } from 'node:fs';
const SRC = new URL('../../src/', import.meta.url);
/** What calls back later, for something that was heard or for the time that went by. */
const STARTS = /^(?:subscribe|setInterval|setTimeout|whenBackInView|waitForModel|watch(?!Presses)[A-Z]\w*)$/u;
/** By how each keeps from a press what it draws, how many there are in each file. */
const LOOKED_AT = {
    'draws the page by App.render or its FrameDraw, which wait for the release': {
        'app/content-loading.ts': 3, 'app/controller.ts': 8, 'app/keep-read.ts': 2, 'features/approvals/review.ts': 2, 'features/chat/delivery.ts': 6, 'features/chat/file-in.ts': 1, 'features/chat/model-wait.ts': 1,
    },
    'waits by unlessPressed, or by a FrameDraw of its own': {
        'app/navigation.ts': 2, 'features/activity/activity.ts': 1, 'features/browser/session.ts': 1, 'features/chat/chat-memory.ts': 1, 'features/memory/note.ts': 2, 'features/search/search.ts': 2, 'features/settings/data-controls.ts': 2, 'features/settings/settings.ts': 3, 'features/settings/skills.ts': 1,
    },
    'takes no control away that can be pressed: it changes words, or draws nothing': {
        'components/call-sound.ts': 1, 'components/content-state.ts': 2, 'components/elapsed.ts': 2, 'components/floating.ts': 1, 'components/loading-image.ts': 1, 'features/chat/call-ring.ts': 1, 'features/chat/file-drop.ts': 1, 'features/library/live-library.ts': 2, 'features/memory/said.ts': 2, 'features/schedule/next-run.ts': 1, 'features/settings/model-asking.ts': 1,
    },
};
/** How many of them `source` has. */
function starts(source) {
    let count = 0;
    const look = (node) => {
        if (ts.isCallExpression(node) && STARTS.test(ts.isPropertyAccessExpression(node.expression) ? node.expression.name.text : node.expression.getText()))
            count++;
        ts.forEachChild(node, look);
    };
    look(ts.createSourceFile('source.ts', source, ts.ScriptTarget.Latest, true));
    return count;
}
test('each that starts by itself is found', () => {
    assert.equal(starts('port.subscribe(draw); watchSkills(a, b, c); window.setTimeout(draw, 1); setInterval(draw, 1); const stop = whenBackInView(draw);'), 5);
    assert.equal(starts('function subscribe(): void { } watchPresses(window); draw(); // setTimeout(draw)'), 0);
});
test('nothing that starts by itself draws under a press unlooked at', () => {
    const found = {};
    for (const file of readdirSync(SRC, { recursive: true }).map(name => name.replaceAll('\\', '/')).sort()) {
        // press.ts is what they wait by.
        if (!/^(?:(?:app|components|features|machine)\/.*|machine)\.ts$/u.test(file) || file === 'components/press.ts')
            continue;
        const count = starts(readFileSync(new URL(file, SRC), 'utf8'));
        if (count > 0)
            found[file] = count;
    }
    assert.deepEqual(found, Object.assign({}, ...Object.values(LOOKED_AT)), 'does it draw something the owner can be holding down? Then by unlessPressed or a FrameDraw; and list it here');
});
