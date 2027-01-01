"""The app for people who use a screen reader or a keyboard alone, or who need contrast (#1086):
axe-core over each page in both themes and at two widths, what the owner must be able to do
done with the keyboard, and a waiting card said once. A person with a screen reader still has
to try it: these find only some of what's wrong."""
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import shutil
import threading
import unittest
from playwright.sync_api import Error as PlaywrightError, expect, sync_playwright

ROOT = Path(__file__).resolve().parents[2]
MADE = 'const disposeAgentControl'
# axe-core is a development dependency for this test alone. Nothing of it is ever in dist/.
AXE = ROOT / 'node_modules' / 'axe-core' / 'axe.min.js'
SEVERE = """async () => {
    // Its label-content-name-mismatch rule is NAMES' work here: it counts words hidden from a screen reader, such as
    // those in a picture of a document, takes two words in two elements for one, and knows nothing of a description.
    const found = await axe.run(document, { resultTypes: ['violations'], iframes: false, rules: { 'label-content-name-mismatch': { enabled: false } } });
    return found.violations.filter(rule => ['serious', 'critical'].includes(rule.impact)).flatMap(rule => rule.nodes.map(node =>
        `${rule.id} (${rule.impact}) ${node.target.join(' ')}: ${[...node.any, ...node.all, ...node.none].map(check => check.message).join(' ')}`));
}"""
# A control with a name of its own is found by the words on it, its first ones, and says the rest of them too.
NAMES = """() => {
    const plain = text => ` ${text.toLowerCase().replace(/[^\\p{L}\\p{N}]+/gu, ' ').trim()} `, wrong = [];
    for (const control of document.querySelectorAll(':is(button, summary, a[href], [role=option])[aria-label]')) {
        const name = plain(control.ariaLabel), all = name + plain(control.getAttribute('aria-description') ?? '');
        const texts = document.createTreeWalker(control, NodeFilter.SHOW_TEXT);
        for (let first = true; texts.nextNode();) {
            const words = plain(texts.currentNode.data), on = texts.currentNode.parentElement;
            if (!words.trim() || !on.checkVisibility({ visibilityProperty: true }) || on.closest('[aria-hidden=true]') || (on.closest('kbd') && control.hasAttribute('aria-keyshortcuts')))
                continue;
            if (!(first ? name : all).includes(words))
                wrong.push(`${control.ariaLabel}: doesn't say "${words.trim().slice(0, 60)}"`);
            first = false;
        }
    }
    return wrong;
}"""
# Nothing open, and the page as it is at the start. The demo has a model and its usage: those come back, not nothing.
CLEAR = """([wide]) => {
    const app = window.__app, own = window.__own ??= { model: app.adapter.model, usage: app.adapter.usage };
    app.dialogs.closeAll();
    app.dock.close();
    document.body.click();
    document.querySelectorAll('#toast-root .toast').forEach(toast => toast.remove());
    app.adapter.call = undefined;
    app.adapter.setup = undefined;
    app.adapter.memoryDetails = undefined;
    Object.assign(app.adapter, own);
    app.adapter.inbox = undefined;
    app.adapter.agentFiles = undefined;
    app.adapter.attention = undefined;
    app.adapter.happenings = undefined;
    app.adapter.goals = undefined;
    if (window.__goals)
        [app.adapter.state.goals, window.__goals] = [window.__goals, undefined];
    app.adapter.feed = undefined;
    app.adapter.sideChats = undefined;
    app.adapter.state.messages = app.adapter.state.messages.filter(message => message.id !== 'gave');
    app.ui.navSearch = '';
    app.adapter.state.mode = 'scripted';
    app.adapter.state.turn = 'idle';
    app.adapter.chatSession.preview('ready', 'reference');
    app.approvals.port.reset();
    app.approvals.notices('reference').forEach(notice => app.approvals.dismiss(notice.id));
    ['feed', 'ideas'].forEach(area => app.contentLoading.endPreview(area));
    Object.assign(app.ui, { navOpen: wide, contextOpen: false, pageNavOpen: false, contextTab: 'identity', libraryLayout: 'grid', selectionMode: false, goalExamples: false, ideaExamples: false, showArchived: false });
    app.navigate('chat', 'reference');
}"""
SETUP = """
    const steps = more => ({ kind: 'read', setup: { tier: 'file', keys: 0, codes: 0, codesUnconfirmed: false, lastBackup: null, windowsSetup: false, roomDisk: null, processLimitsOnly: false, keepRunning: null, stopped: null, paused: null, away: 7, ...more } });
    const setup = more => { app.adapter.setup = { current: () => steps(more), refresh: async () => {}, pause: async () => ({ kind: 'paused' }), resume: async () => ({ kind: 'resumed', missed: [] }), setAway: async () => ({ kind: 'set' }), remembers: () => false, remember: () => {} }; };
"""
CONNECTED = "app.adapter.state.mode = 'live';" + SETUP + "setup({});"
# The broker went away.
LOST = "app.adapter.chatSession.connection = { kind: 'unavailable', detail: 'Hatchling isn\u2019t answering.' };"
# The owner's memory, as Hatchling gives it: the side panel's cover, and the file it opens.
MEMORY = CONNECTED + """
    app.adapter.memoryDetails = { newest: () => 'Dec 20, 2026', listed: () => 'read', of: () => ({ origin: 'Approved by you', kind: 'About you' }), retry: async () => {}, readDocument: async () => ({ kind: 'read', version: 'v1', text: '# Memory\\n\\n## About you\\n\\n- Lives in York. <!-- m:user/m1 -->\\n- Has a cat. <!-- m:user/m2 -->\\n' }) };
    app.ui.contextOpen = true;
    app.render();
"""
# An install that keeps some of everything (#526): `keeps` is the stand-in's, for a test to change.
KEEPS = CONNECTED + """
    const GB = 1e9, keeps = window.__keeps = { files: [{ name: '0001-brief.pdf', bytes: 48200 }, { name: '0002-a_much_longer_name_than_a_card_is_wide_for_the_budget_2026.xlsx', bytes: 1048576 }], failed: null, items: 12, forgotten: 1, used: 1.2 * GB, asked: [], looked: [] };
    const read = app.adapter.setup.current;
    app.adapter.setup.current = () => ({ kind: 'read', setup: { ...read().setup, windowsSetup: true, lastBackup: 1760000000, roomDisk: { state: 'open', off: null, cap: 10 * GB, used: keeps.used, free: 10 * GB - keeps.used, onDisk: 10 * GB, hostFree: 90 * GB } } });
    app.adapter.inbox = { takes: chatId => chatId === 'main', give() {}, sends: () => [], retry() {}, dismiss() {}, given: () => undefined, refresh: async () => {}, opened: async () => { keeps.looked.push('inbox'); },
        waiting: () => keeps.waits ?? [], waitingUnread: () => keeps.waits ? 1 : 0, waitingFailed: () => false, held: id => (keeps.waits ?? []).find(file => file.id === id), answer: async () => ({ ok: true, message: 'It\u2019s in the agent\u2019s inbox now.' }), current: () => keeps.failed === null ? { kind: 'read', files: keeps.files } : { kind: 'failed', detail: keeps.failed },
        remove: async name => { keeps.asked.push(name); keeps.files = keeps.files.filter(file => file.name !== name); app.render(); return { ok: true, message: 'Removed from the agent\u2019s inbox.' }; } };
    app.adapter.agentFiles = { current: () => ({ kind: 'read', files: [], folders: [], unnamed: [], standing: { conversation: 1, given: 0, givenLimit: 16, read: 0, readLimit: 134217728, files: 5, fileLimit: 64, filesInAll: 5, filesInAllLimit: 4096, bytes: 2048, byteLimit: 268435456, off: false } }), refresh: async () => {}, chosen: () => new Set(), clearChosen() {}, downloading: () => false, downloadProgress: () => null, givenIn: () => [], givenElsewhere: () => [] };
    app.adapter.memoryDetails = { newest: () => null, listed: () => 'read', of: () => undefined, mode: () => 'ask', loop: () => ({ kind: 'off' }), retry: async () => {}, opened: async () => {}, measure: async () => { keeps.looked.push('memory'); },
        usage: () => ({ kind: 'read', items: keeps.items, size: '3.4 KB', sources: [], scopes: [], health: 'The agent can be shown all of it at once.', file: 'The MEMORY file is within its limits.', unreadable: 0 }),
        forgotten: () => ({ kind: 'read', entries: Array.from({ length: keeps.forgotten }, (_, place) => ({ id: `user/f${place}`, body: 'Their cat is Biscuit.', date: 'Forgotten Dec 20, 2026.' })) }),
        readDocument: async () => ({ kind: 'read', version: 'v1', text: '# Memory\\n\\n## About you\\n\\n- Lives in York. <!-- m:user/m1 -->\\n' }), saveDocument: async (text, version, confirm) => { keeps.asked.push([text, confirm]); const counts = { kept: text.split('\\n').filter(line => line.startsWith('- ')).length - 1, changed: 0, forgotten: 0 }; return confirm ? { kind: 'saved', ...counts, text, version: 'v2' } : { kind: 'would', ...counts }; } };
"""
# General in Settings: what the model, memory, the pause and usage read as, which a test changes. `__asked` is what was asked for again.
GENERAL = CONNECTED + """
    const spent = { today: 54000, month: 900000, monthOf: '2026-12', costToday: 120000, costMonth: 2400000 }, day = place => ({ date: `2026-12-${23 - place}`, calls: 12, inputTokens: 48000, outputTokens: 6000, unreported: 0, cachedTokens: 9000, costMicroUsd: 120000 });
    const served = { endpoint: 'http://127.0.0.1:11434/v1', configured: 'gemma4:12b', chosen: null, available: ['gemma4:12b', 'qwen3.5:9b'], window: 32768, size: 8.1e9, onCpu: 0, other: null, switched: false, servers: [{ label: 'first', endpoint: 'http://127.0.0.1:11434/v1', name: 'gemma4:12b' }, { label: 'other', endpoint: 'https://openrouter.ai/api/v1', name: 'z-ai/glm-5.4' }], server: 'first', reasoningConfigured: 'provider-default', reasoningChosen: null };
    const general = window.__general = { mode: 'automatic', listed: 'read', refused: null, model: { kind: 'read', model: served }, setup: app.adapter.setup.current(),
        usage: { kind: 'read', usage: { counted: true, days: Array.from({ length: 7 }, (_, place) => day(place)), models: [], limits: { daily: 500000, monthly: null, dailySpend: null, monthlySpend: 100000000 }, spent, pricesOf: '2026-12-01', limitsUnread: false, spentUnread: false } } };
    window.__asked = [];
    const port = name => ({ current: () => general[name], refresh: async () => { window.__asked.push(name); } });
    app.adapter.model = { ...port('model'), check: async () => general.model, settling: () => () => {}, choose: async chosen => { window.__asked.push(chosen); general.model = { kind: 'read', model: { ...served, chosen } }; return { ok: true, message: 'Done.' }; } };
    app.adapter.usage = { ...port('usage'), context: () => null };
    Object.assign(app.adapter.setup, port('setup'));
    if (general.setup.kind === 'read')
        general.setup = { kind: 'read', setup: { ...general.setup.setup, away: 7 } };
    const choose = (id, value) => { const list = document.getElementById(id); list.value = value; list.dispatchEvent(new Event('input', { bubbles: true })); };
    app.adapter.memoryDetails = { newest: () => null, of: () => undefined, mode: () => general.mode, listed: () => general.listed, refused: () => general.refused, loop: () => ({ kind: 'off' }), opened: async () => {}, retry: async () => { window.__asked.push('memory'); } };
    const refuse = refused => { const failed = { kind: 'failed', detail: 'It may not be read.', refused }; Object.assign(general, { mode: 'unread', listed: 'failed', refused, model: failed, setup: failed, usage: failed }); };
"""
# The buttons that change the model: whether each can't be pressed, its box, and what it says.
BUTTONS = "() => ['use-this-model', 'model-refresh', 'model-as-set-up', 'think-this-way', 'think-as-set-up', 'switch-to-other'].map(id => { const button = document.getElementById(id), box = button.getBoundingClientRect(); return [id, button.ariaDisabled === 'true', box.width, box.height, button.innerText]; })"
# What waits for the owner, and what happened: a stand-in's, by the names the app gives them.
WAITS = CONNECTED + """
    const at = hours => new Date(Date.now() - hours * 3600000).toISOString();
    app.adapter.attention = { items: () => [{ id: 'held:s1', title: 'Send the weekly summary', detail: 'It was due while Hatchling was off.', when: 'Mon 08:00', result: null, actions: ['retry', 'resolve'] }], view: () => 'read', opened() {}, act: async () => ({ ok: true, message: '' }) };
    app.adapter.happenings = { missing: () => ['your feed'], read: () => true, opened() {}, shown() {}, shownElsewhere: () => false, waiting: () => true, isNew: item => item.id === 'h1',
        items: () => [['ran', 'Scheduled work ran', 1], ['unfinished', 'Scheduled work didn\u2019t finish', 2], ['file', 'The agent gave you a file', 30], ['post', 'A new post in your feed', 31], ['stopped', 'An answer was cut short', 32]].map(([kind, title, hours], place) => ({ id: `h${place + 1}`, at: at(hours), kind, title, detail: 'Water the plants', opens: { page: 'schedule', item: '' } })) };
"""
# A schedule whose last run ran out, with where it got to, long and with a word that doesn't break.
NOTED = WAITS + """
    const [first] = app.adapter.state.jobs;
    app.adapter.attention.note = id => id === first.id ? { text: 'Done: pages 1 to 12.\\nLeft: ' + 'https://a.example/'.padEnd(300, 'page') + '\\n' + 'Look at the next page. '.repeat(80), at: 'Mon 08:00', isCut: true } : undefined;
    app.adapter.attention.clearNote = async () => { app.adapter.attention.note = () => undefined; return { ok: true, message: 'Cleared.' }; };
"""
# Side chats, connected (WO-078): the demo's stand in for the owner's, and `sides` says how they are. 'chat-far' is one
# the app doesn't know yet.
SIDES = CONNECTED + """
    const sides = { list: { kind: 'read' }, waits: {}, gone: [], separate: '', uses: {} };
    app.adapter.sideChats = { list: () => sides.list, refresh: async () => {}, mayHave: id => id === 'chat-far', turn: id => id === 'chat-0' || id in sides.waits ? 'working' : 'idle', waitsFor: id => sides.waits[id] ?? null, missed: () => null, stop: async () => ({ ok: true, message: 'Stopped.' }), gone: () => sides.gone.splice(0), sharing: id => id === sides.separate || id in sides.uses ? 'separate' : 'shared', uses: id => sides.uses[id] ?? [], usedBy: of => Object.keys(sides.uses).filter(id => sides.uses[id].includes(of)), usedOthers: id => id in sides.uses, called: id => `\u201c${id}\u201d`, share: async () => ({ ok: true, message: 'This chat is shared now.' }), schedules: () => [], remove: async () => ({ ok: true, message: 'Deleted.' }) };
    app.adapter.state.chats[1].unread = true;
"""
# One of them kept separate (WO-082), with a memory of its own: 'chat-0', which `APART_MEMORY` opens the page of.
APART = SIDES + """
    sides.separate = 'chat-0';
    app.adapter.memoryDetails = { newest: () => null, listed: () => 'read', of: () => undefined, mode: () => 'ask', loop: () => ({ kind: 'off' }), retry: async () => {}, opened: async () => {}, inChats: () => ['chat-0'], measure: async () => {}, usage: () => ({ kind: 'read', items: 12, size: '3.4 KB', sources: [], scopes: [], health: 'The agent can be shown all of it at once.', file: 'The MEMORY file is within its limits.', unreadable: 0 }), forgotten: () => ({ kind: 'read', entries: [] }), restore: async () => ({ ok: true, message: 'It\u2019s kept again.' }),
        ofChat: async () => ({ kind: 'read', entries: [{ id: 'user/s1', title: 'The surprise', body: 'The surprise is on Friday, and nobody at home may hear of it before then.', date: 'Dec 20, 2026', type: 'Fact' }], forgotten: [{ id: 'user/s2', body: 'The cake is ordered.', date: 'Forgotten Dec 21, 2026.' }], unreadable: 1 }) };
"""
APART_MEMORY = "app.navigate('chat', 'chat-0'); document.querySelector('#chat-separate').click(); return (async () => { while (document.querySelectorAll('.chat-memory-entry').length < 2) await new Promise(requestAnimationFrame);"
# What's under 44 px high to a finger in Settings: a press 21 px over or under its middle doesn't reach it. A closed list's line is part of the list.
SMALL = """() => [...document.querySelectorAll('.settings-dialog :is(button, select, input, summary)')].filter(node => node.checkVisibility() && node.closest('.settings-nav > button, .chosen-line') === null).filter(node => {
    const target = node.closest('label.toggle-row') ?? node;
    target.scrollIntoView({ block: 'center' });
    const box = target.getBoundingClientRect(), x = box.left + box.width / 2, y = box.top + box.height / 2;
    return [-21, 21].some(by => { const there = document.elementFromPoint(x, y + by); return there === null || !(target.contains(there) || there.contains(target) && there.localName === 'label'); });
}).map(node => node.id || node.ariaLabel || node.textContent)"""
# A long import, seen before it's added: many memories, one of many paragraphs, one kept already.
LONG_IMPORT = """
    app.openSettings('data'); document.querySelector('#data-import').click();
    document.querySelector('#field-body').value = `## About your work\\n${Array.from({ length: 60 }, (_, place) => `- Fact ${place}, which goes on for a while so that it takes more than one line in a narrow window.`).join('\\n')}\\n## About you\\n- Has two cats.\\n\\n  The black one is old.\\n- Lives in York.`;
    document.querySelector('.memory-import-dialog [type=submit]').click();
    return (async () => { while (!document.querySelector('.import-review')) await new Promise(requestAnimationFrame); })();
"""
# What the agent gave (#521), under an answer with a block of code: a stand-in Library, in which `given.hold` keeps a
# look from being read until the test lets it. The real one's reading and checking is live-agent-files.test.mjs's.
GIVEN = CONNECTED + """
    const given = window.__given = { looks: new Map(), asked: [], hold: null, texts: {
        f1: '# Notes\\n\\nA first line.\\n<img src=x onerror="window.__hit = 1">\\n<script>window.__hit = 1</' + 'script>\\n[a link](https://example.test) and \\u202Eback\\u202C again\\n' + Array.from({ length: 34 }, (_, place) => `Line ${place}, which goes on for long enough to need a second one in a narrow window.`).join('\\n'),
        f2: '#!/bin/sh\\necho ready' } };
    const base = { sha256: 'ab'.repeat(32), keptAt: '2026-12-20T09:00:00Z', reply: 'run-1', conversation: 1 };
    const files = [{ ...base, id: 'f1', name: 'notes-from-the-long-weekend-away-with-everything-in-them.md', bytes: 48200 }, { ...base, id: 'f2', name: 'setup.sh', bytes: 21 }, { ...base, id: 'f3', name: 'report.pdf', bytes: 2048 }, { ...base, id: 'f4', name: 'readings.csv', bytes: 3145728 }];
    const folders = [{ ...base, id: 'd1', name: 'site', files: 3, bytes: 4096, leftOut: { links: 1, mounts: 0, others: 0 } }];
    app.adapter.agentFiles = { current: () => ({ kind: 'read', files, folders, unnamed: [], removed: [], standing: { conversation: 1, given: 5, givenLimit: 16, read: 0, readLimit: 134217728, files: 5, fileLimit: 64, filesInAll: 7, filesInAllLimit: 4096, bytes: 2048, byteLimit: 268435456, off: false } }), refresh: async () => {},
        chosen: () => new Set(), choose() {}, clearChosen() {}, downloading: () => false, downloadProgress: () => null, offered: () => undefined, offeredFolder: () => undefined, givenElsewhere: () => [],
        givenIn: id => id === 'gave' ? [...folders.map(folder => ({ kind: 'folder', folder })), ...files.map(file => ({ kind: 'file', file }))] : [],
        download: async id => { given.asked.push(['download', id]); return { ok: true, message: 'Gave your browser it, to save.' }; }, saveText: (name, text) => { given.asked.push(['save', name, text]); return { ok: true, message: `Gave your browser ${name}, to save.` }; },
        look: (id, page) => given.looks.get(page + id), closeLook: (id, page) => { given.looks.delete(page + id); app.render(); },
        openLook: async (id, page) => {
            const look = { kind: 'reading' };
            given.asked.push(['look', id]); given.looks.set(page + id, look); app.render();
            await given.hold;
            if (given.looks.get(page + id) === look) { given.looks.set(page + id, { kind: 'shown', text: given.texts[id], cut: id === 'f1' }); app.render(); }
        } };
    app.adapter.state.messages.push({ id: 'gave', chatId: 'main', time: '9:42 am', source: null, reaction: null, kind: 'text', role: 'agent', text: 'Here is what you asked for.\\n\\n```python\\nprint("a line of code that is a good deal longer than the bubble it is in, so that it has to be scrolled sideways to be read")\\n```\\n\\nAnd the files.' });
    app.navigate('chat', 'main');
"""
# The notes' card opened, and the start of them on the page.
LOOKED = "document.querySelector('#look-f1-open').click(); return (async () => { while (!document.querySelector('#look-f1-text')) await new Promise(requestAnimationFrame); })();"
OPEN = "document.querySelector('.cover-memory').click(); return (async () => { while (!document.querySelector('.memory-file-dock')) await new Promise(requestAnimationFrame);"
CALL = """
    const call = view => { app.adapter.call = { takes: () => true, current: () => view, start() {}, mute() {}, hush() {}, end() {}, dismiss() {}, level: () => 0 }; app.render(); };
"""
SECTIONS = ('general', 'security', 'connectors', 'wallet', 'secure', 'permissions', 'skills', 'channels', 'devices', 'data', 'help', 'legal')
# Each page, and the main states of them: what's done to get there. What changes the demo's own state comes last.
# Two files of one name that wait for the owner's yes, one of them answered with no word back yet.
ASKED_FILES = """keeps.waits = [{ id: 'w-1', state: 'waits', answered: null }, { id: 'w-2', state: 'waits', answered: null }, { id: 'w-3', state: 'unsure', answered: true }]
    .map((file, at) => ({ chatId: 'main', name: 'keys.txt', bytes: 2048, since: 1790000000 + at * 7200, answering: null, ...file }));
"""
STATES = {
    'chat': '',
    'main chat': "app.navigate('chat', 'main');",
    'connector chat': "app.navigate('chat', 'chat-whatsapp');",
    'chat list': "app.adapter.state.chats[1].unread = true; app.ui.navOpen = true; app.render();",
    'archived chats': "app.ui.showArchived = true; app.ui.navOpen = true; app.render();",
    'waiting card': "app.approvals.port.preview('network', 'reference');",
    'cards to go through': "app.approvals.port.preview('multiple', 'reference');",
    'card of several memories': "app.approvals.port.preview('batch', 'reference');",
    'answer not taken': "app.approvals.port.preview('lapsed', 'reference'); app.render(); return new Promise(done => setTimeout(done, 600)).then(() => document.querySelector('[id^=approval-once-]').click());",
    'side panel': "app.ui.contextOpen = true; app.render();",
    'side panel, activity': "app.ui.contextOpen = true; app.ui.contextTab = 'activity'; app.render();",
    'side panel, schedule': "app.ui.contextOpen = true; app.ui.contextTab = 'schedule'; app.render();",
    'side panel, approvals': "app.approvals.port.preview('network', 'reference'); app.ui.contextOpen = true; app.ui.contextTab = 'approvals'; app.render(); document.querySelectorAll('.approval-record').forEach(record => { record.open = true; });",
    'a schedule': "app.ui.contextOpen = true; app.ui.contextTab = 'schedule'; app.render(); document.querySelector('.context-job').click();",
    'more menu': "document.querySelector('#rail-more').click();",
    'model menu': "document.querySelector('.context-bar details:not(#window-use-menu) > summary').click();",
    'context panel': "document.querySelector('#window-use-trigger').click();",
    'dialog': "app.dialogs.confirm('Delete this side chat?', 'It goes from this demo.', () => {}, { label: 'Delete chat', danger: true });",
    'search': "app.openSearch();",
    'search, nothing found': "app.openSearch(); const sought = document.querySelector('#workspace-search'); sought.value = 'no such thing 99z'; sought.dispatchEvent(new Event('input'));",
    'new schedule': "app.navigate('schedule'); [...document.querySelectorAll('main .button')].find(each => each.textContent.includes('New schedule')).click();",
    'shortcuts': "document.dispatchEvent(new KeyboardEvent('keydown', { key: '/', ctrlKey: true, bubbles: true }));",
    'previews': "app.openScenarios();",
    'activity': "app.openThread('t-weekend');",
    'document': "app.openArtifact('weekend');",
    'memory document': "app.openMemoryDocument('identity-soul');",
    'connected, side panel': MEMORY,
    'connected, memory file': MEMORY + OPEN + " })();",
    'connected, memory file, beside the chat': MEMORY + OPEN + " document.querySelector('.memory-file-dock [aria-pressed]').click(); })();",
    'connected, memory file, editing': MEMORY + OPEN + " document.querySelector('.memory-file-dock .document-format-toolbar > .button').click(); })();",
    'given by the agent': GIVEN,
    'given by the agent, looking inside': GIVEN + LOOKED,
    'given by the agent, not read yet': GIVEN + "given.hold = new Promise(() => {}); document.querySelector('#look-f1-open').click();",
    'given by the agent, a look that failed': GIVEN + "given.looks.set('chatf1', { kind: 'failed', detail: 'The file didn\u2019t arrive whole. Try again.' }); given.looks.set('chatf2', { kind: 'nothing', detail: 'It isn\u2019t plain text, so there\u2019s nothing to show. You can still download it.' }); app.render();",
    'given by the agent, a file\u2019s menu': GIVEN + "document.querySelector('#given-menu-f1 > summary').click();",
    'given by the agent, in the library': GIVEN + "app.navigate('library');",
    'given by the agent, in the library, looking inside': GIVEN + "app.navigate('library'); document.querySelector('#given-open-f1').click(); document.querySelector('#given-look-f1-open').click(); return (async () => { while (!document.querySelector('#given-look-f1-text')) await new Promise(requestAnimationFrame); })();",
    'browser session': "app.openBrowser('browser-idle');",
    'working': "app.adapter.state.turn = 'working'; app.render();",
    'offline': "app.adapter.chatSession.preview('offline', 'reference');",
    'signed out': "app.adapter.chatSession.preview('session-expired', 'reference');",
    'locked': "app.adapter.chatSession.connection = { kind: 'locked', detail: 'Unlock it in a terminal on this machine.' }; app.render();",
    'history not loaded': "app.adapter.chatSession.preview('history-error', 'reference');",
    'history loading': "app.adapter.chatSession.preview('history-loading', 'reference');",
    'notices': "app.toast('Saved.'); app.toast('That could not be saved.', true);",
    'feed': "app.navigate('feed');",
    'feed loading': "app.navigate('feed'); app.contentLoading.preview('feed', 'loading');",
    'ideas': "app.navigate('ideas');",
    'ideas not loaded': "app.navigate('ideas'); app.contentLoading.preview('ideas', 'error');",
    'goals': "app.navigate('goals');",
    'memory': "app.navigate('memory');",
    'library': "app.navigate('library');",
    'choosing in the library': "app.ui.selectionMode = true; app.navigate('library'); document.querySelector('.artifact-preview').click();",
    'library as a list': "app.ui.libraryLayout = 'list'; app.navigate('library');",
    'system files': "app.navigate('library', 'system');",
    'trash': "app.navigate('library', 'trash');",
    'browser': "app.navigate('browser');",
    'schedule': "app.navigate('schedule');",
    'notifications': "app.navigate('notifications');",
    'published': "app.navigate('published', 'none');",
    'setup': SETUP + "setup({}); app.navigate('setup');",
    'paused': SETUP + "setup({ paused: { since: 1760000000, by: 'owner' } }); app.navigate('goals');",
    'a call': CALL + "call({ kind: 'on', phase: 'speaking', muted: false, unsent: 'words not sent' });",
    'a call, listening': CALL + "call({ kind: 'on', phase: 'listening', muted: false, unsent: null });",
    'a call, muted': CALL + "call({ kind: 'on', phase: 'working', muted: true, unsent: '' });",
    'a call with much to read': CALL + "call({ kind: 'on', phase: 'speaking', muted: true, unsent: 'words not sent '.repeat(400) });",
    'a call beside the side panel': CALL + "app.ui.contextOpen = true; call({ kind: 'on', phase: 'speaking', muted: false, unsent: null });",
    'a call beside a document': CALL + "app.dock.open('A document', Object.assign(document.createElement('p'), { textContent: 'Its words.' })); call({ kind: 'on', phase: 'listening', muted: true, unsent: null });",
    'a call on another page': CALL + "app.navigate('goals'); call({ kind: 'on', phase: 'working', muted: false, unsent: null });",
    'the way to call': CALL + "app.adapter.state.mode = 'live'; app.navigate('chat', 'main'); call({ kind: 'none' });",
    'a call that broke off': CALL + "call({ kind: 'over', detail: 'The microphone went away.', asked: false });",
    **{f'settings, {section}': f"app.openSettings('{section}');" for section in SECTIONS},
    **{f'settings, {name}': f"app.openSettings('{section}'); document.querySelector('.settings-pane {found}').click();" for name, section, found in (
        ('a connector', 'connectors', '.connector-row'), ('a skill', 'skills', '.skill-row'), ('a credential', 'secure', '.secure-store-intro > .button'),
        ('payment methods', 'wallet', '.wallet-method button'), ('websites', 'permissions', '.reference-list button'))},
    **{f'connected, {page}': CONNECTED + f"app.navigate('{page}');" for page in ('chat', 'feed', 'ideas', 'goals', 'memory', 'library', 'schedule', 'notifications')},
    **{f'connected, settings, {section}': CONNECTED + f"app.openSettings('{section}');" for section in SECTIONS if section not in ('secure', 'channels', 'devices')},
    'connected, side chats': SIDES + "app.navigate('chat', 'main'); app.ui.navOpen = true; app.render(); document.querySelector('.chat-nav-row summary').click();",
    'connected, a message that waits for another chat': SIDES + "sides.waits.main = 'chat-0'; app.navigate('chat', 'main');",
    'connected, asked in two other chats': SIDES + "app.approvals.port.preview('network', 'chat-0'); sides.waits.main = 'chat-0'; app.approvals.port.preview('multiple', 'reference'); app.navigate('chat', 'main'); app.ui.navOpen = true; app.render();",
    'connected, no side chat yet': SIDES + "window.__chats = app.adapter.state.chats; app.adapter.state.chats = window.__chats.filter(chat => chat.id === 'main'); app.navigate('chat', 'main'); app.ui.navOpen = true; app.render(); app.adapter.state.chats = window.__chats;",
    'connected, side chats not read': SIDES + "sides.list = { kind: 'failed', why: 'Your side chats can\u2019t be read. Hatchling\u2019s log says why.' }; app.navigate('chat', 'chat-far'); app.ui.navOpen = true; app.render();",
    'connected, a side chat still to come': SIDES + "sides.list = { kind: 'unread' }; app.navigate('chat', 'chat-far');",
    'connected, naming a side chat': SIDES + "app.navigate('chat', 'main'); app.ui.navOpen = true; app.render(); document.querySelector('.side-chat-heading [aria-label=\"New side chat\"]').click();",
    'connected, a chat kept separate': APART + "app.navigate('chat', 'chat-0'); app.ui.navOpen = true; app.render(); if (document.querySelectorAll('.chat-separate').length !== 2) throw new Error('it isn\u2019t said');",
    'connected, a separate chat\u2019s memory': APART + APART_MEMORY + " })();",
    'connected, a separate chat to be shared': APART + APART_MEMORY + " document.querySelector('.sharing-option > input[value=shared]').click(); if (document.querySelector('#chat-memory-change').disabled) throw new Error('it can\u2019t be changed'); })();",
    # One that may use others (#1494): with ticks to keep, and in the list and the header.
    'connected, what a separate chat may use': APART + APART_MEMORY + " document.querySelector('.sharing-option > input[value=uses]').click(); document.querySelector('#chat-pick-main').click(); if (document.querySelector('#chat-memory-change').disabled) throw new Error('it can\u2019t be changed'); document.querySelector('.chat-picks').scrollIntoView(); })();",
    'connected, a chat that may use others': APART + "sides.uses['chat-0'] = ['main', 'shared']; app.navigate('chat', 'chat-0'); app.ui.navOpen = true; app.render(); if ([...document.querySelectorAll('.chat-separate')].filter(one => one.textContent === 'Uses others').length !== 2) throw new Error('it isn\u2019t said');",
    'connected, a chat that keeps some, on the memory page': APART + "app.navigate('memory'); if (!document.querySelector('.chats-keeping')) throw new Error('it isn\u2019t said');",
    'connected, deleting a side chat': SIDES + "app.navigate('chat', 'main'); app.ui.navOpen = true; app.render(); document.querySelector('.chat-nav-row .menu .danger').click();",
    'connected, a side chat deleted on another device': SIDES + "app.navigate('chat', 'main'); app.ui.draft = 'Words not sent'; app.saveComposer(); sides.gone = [{ id: 'main', title: 'Taxes' }]; app.render();",
    'connected, a side chat deleted with a message on its way': SIDES + "app.navigate('chat', 'main'); app.ui.draft = 'Words not sent'; app.delivery.left = () => ({ unsent: [], unsure: [{ command: { type: 'chat.send', text: 'Words that may have arrived' } }] }); sides.gone = [{ id: 'main', title: 'Taxes' }]; app.render();",
    'connected, files are in the main chat': SIDES + "app.navigate('chat', 'chat-0'); document.querySelector('.give-file-button').click();",
    'connected, general, all of it read': GENERAL + "app.openSettings('general');",
    'connected, general, the end': GENERAL + "app.openSettings('general'); const pane = document.querySelector('.settings-pane'); pane.scrollTop = pane.scrollHeight;",
    'connected, general, with a message that waits for another chat': GENERAL + "app.adapter.sideChats = { list: () => ({ kind: 'read' }), refresh: async () => {}, mayHave: () => false, turn: () => 'working', waitsFor: id => id === 'chat-0' ? 'main' : null, missed: () => null, stop: async () => ({ ok: true, message: '' }), gone: () => [], sharing: () => 'shared', schedules: () => [], remove: async () => ({ ok: true, message: '' }) }; app.openSettings('general'); if (!document.querySelector('#model-waits')) throw new Error('it isn\u2019t said');",
    'connected, general, what a level and being away mean': GENERAL + "app.openSettings('general'); document.querySelectorAll('.more-said').forEach(more => { more.open = true; });",
    'connected, general, chosen and not applied': GENERAL + "app.openSettings('general'); choose('field-model', 'qwen3.5:9b'); choose('field-reasoning', 'high'); choose('field-away-after', 'never');",
    'connected, general, none of it may be read': GENERAL + "refuse('may-not'); app.openSettings('general');",
    'connected, general, no model yet': GENERAL + "general.model = { kind: 'read', model: { ...served, endpoint: null, configured: null, servers: [], available: null } }; app.openSettings('general');",
    'connected, general, no model yet, and others set up': GENERAL + "general.model = { kind: 'read', model: { ...served, endpoint: null, configured: null, available: null, size: null, servers: [{ label: 'first', endpoint: null, name: null }, served.servers[1]] } }; app.openSettings('general');",
    # Back to a long name with nowhere to break, one chosen from the list, and one to switch to: longer than the card is wide.
    'connected, general, long names': GENERAL + "const long = 'hf.co/some_organisation_with_a_long_name/AnExtremelyLongModelNameWithNowhereToBreakIt_Instruct_GGUF:Q4_K_M'; general.model = { kind: 'read', model: { ...served, configured: long, chosen: long.replace('Q4', 'Q8'), available: [long, long.replace('Q4', 'Q8')], reasoningChosen: 'high', servers: [served.servers[0], { ...served.servers[1], name: long }] } }; app.openSettings('general');",
    # A choice held on its way; and one that couldn't be sent, beside one left from another model.
    'connected, general, a choice on its way': GENERAL + "general.model = { kind: 'read', model: { ...served, chosen: 'qwen3.5:9b', reasoningChosen: 'high' } }; app.adapter.model.check = () => new Promise(resolve => { window.__answer = () => resolve(general.model); }); app.openSettings('general'); window.__before = (" + BUTTONS + ")(); choose('field-model', 'gemma4:12b'); return (async () => { for (let frame = 0; frame < 3; frame++) await new Promise(requestAnimationFrame); document.querySelector('#use-this-model').focus(); document.querySelector('#use-this-model').click(); for (let frame = 0; frame < 120 && !document.querySelector('.waiting-label'); frame++) await new Promise(requestAnimationFrame); })();",
    # The chat while a choice of a model is on its way, with a message that waits for it; and one that wasn't taken, its message back in the box.
    'a message waiting for the model': GENERAL + "app.adapter.model.choose = () => new Promise(resolve => { window.__answer = () => resolve({ ok: true, message: 'Done.' }); }); app.render(); document.querySelector('#model-menu-trigger').click(); [...document.querySelectorAll('#model-menu .menu-popover > button')].find(row => row.textContent === 'qwen3.5:9b').click(); return (async () => { const drawn = async test => { for (let frame = 0; frame < 120 && !test(); frame++) await new Promise(requestAnimationFrame); }; await drawn(() => document.querySelector('#model-menu-trigger').textContent.startsWith('Changing')); app.delivery.enqueue(app.ui.chatId, 'Plan the week with me.', []); await drawn(() => document.querySelector('.outbox-row')); })();",
    'a message back from a model not taken': GENERAL + "app.adapter.model.choose = async () => ({ ok: false, message: 'No.' }); app.render(); document.querySelector('#model-menu-trigger').click(); [...document.querySelectorAll('#model-menu .menu-popover > button')].find(row => row.textContent === 'qwen3.5:9b').click(); app.delivery.enqueue(app.ui.chatId, 'Plan the week with me.', []); return (async () => { for (let frame = 0; frame < 120 && !document.querySelector('#sent-back'); frame++) await new Promise(requestAnimationFrame); })();",
    'connected, general, a choice not sent': GENERAL + "app.openSettings('general'); choose('field-reasoning', 'high'); general.model = { kind: 'read', model: { ...served, chosen: 'qwen3.5:9b' } }; app.adapter.model.check = async () => ({ kind: 'failed', detail: 'No.' }); void app.run({ type: 'settings.telemetry', value: false }, true); return (async () => { const drawn = async id => { for (let frame = 0; frame < 120 && !document.querySelector(id); frame++) await new Promise(requestAnimationFrame); }; await drawn('.choice-said'); choose('field-model', 'gemma4:12b'); document.querySelector('#use-this-model').click(); await drawn('#use-this-model-unsent'); })();",
    'connected, general, security keys, not read': GENERAL + "refuse('could-not'); app.openSettings('general'); document.querySelector('#open-vault-keys').click();",
    'connected, general, not connected any more': GENERAL + LOST + "app.openSettings('general');",
    'connected, general, never read and not connected': GENERAL + LOST + "refuse(undefined); app.openSettings('general');",
    **{f'connected, general, {name}': GENERAL + f"app.openSettings('general'); document.querySelector('#{row}').click();" for name, row in (('adding a model', 'open-add-model'), ('security keys', 'open-vault-keys'), ('usage and limits', 'open-usage'))},
    'connected, your security, security keys': GENERAL + "app.openSettings('security'); document.querySelector('#open-vault-keys').click();",
    'connected, notifications, with things that wait': WAITS + "app.navigate('notifications');",
    'connected, notifications, with a title that goes on and on': WAITS + "const [held] = app.adapter.attention.items(); app.adapter.attention.items = () => [{ ...held, title: 'Look at the plan and say what is next. '.repeat(100) }, { ...held, id: 'held:s2' }]; app.navigate('notifications');",
    'connected, notifications, not connected any more': WAITS + LOST + "app.navigate('notifications');",
    'connected, a number in the rail': WAITS + "app.navigate('goals');",
    'connected, schedule, with where a run got to': NOTED + "app.navigate('schedule');",
    'connected, a number in the rail that may be too low': WAITS + "app.adapter.attention.view = () => 'failed'; app.navigate('goals');",
    'connected, a number in the rail beside the chat': WAITS + "app.navigate('chat', 'main');",
    'connected, not connected any more': CONNECTED + LOST + "app.adapter.goals = { listed: () => 'read', opened: async () => {}, fresh: () => false }; app.navigate('goals');",
    'connected, the settings not connected any more': CONNECTED + LOST + "app.openSettings('permissions');",
    'connected, the feed without its schedules': CONNECTED + "app.adapter.feed = { current: () => ({ kind: 'read', schedules: 'failed', setup: null, writing: false }), retry: async () => false }; app.navigate('feed');",
    'connected, goals not read': CONNECTED + "app.adapter.goals = { listed: () => 'unread', opened: async () => {}, fresh: () => false }; window.__goals = app.adapter.state.goals; app.adapter.state.goals = []; app.navigate('goals');",
    'given by the agent, searched in the library': GIVEN + "app.navigate('library'); app.ui.navSearch = 'notes'; app.render();",
    'connected, data controls': KEEPS + "app.openSettings('data');",
    'connected, data controls, the end': KEEPS + "app.openSettings('data'); const pane = document.querySelector('.settings-pane'); pane.scrollTop = pane.scrollHeight;",
    'connected, your privacy': KEEPS + "app.openSettings('data'); document.querySelector('.privacy-card .button').click();",
    'connected, import memory': KEEPS + "app.openSettings('data'); document.querySelector('#data-import').click();",
    'connected, import memory, what is added': KEEPS + LONG_IMPORT,
    **{f'connected, data controls, {name}': KEEPS + f"app.openSettings('data'); document.querySelector('#data-{name}').click();" for name in ('backup', 'reset', 'space')},
    'connected, given to the agent': KEEPS + "app.navigate('library', 'inbox');",
    'connected, given to the agent, as a list': KEEPS + "app.ui.libraryLayout = 'list'; app.navigate('library', 'inbox');",
    'connected, given to the agent, a file\u2019s menu': KEEPS + "app.navigate('library', 'inbox'); document.querySelector('.artifact-card .menu > summary').click();",
    'connected, given to the agent, nothing yet': KEEPS + "keeps.files = []; app.navigate('library', 'inbox');",
    'connected, files that wait for a yes': KEEPS + ASKED_FILES + "app.navigate('library', 'inbox');",
    'connected, files that wait for a yes, as a list': KEEPS + ASKED_FILES + "app.ui.libraryLayout = 'list'; app.navigate('library', 'inbox');",
    'connected, files that wait for a yes, in Notifications': KEEPS + ASKED_FILES + "app.navigate('notifications');",
    'connected, given to the agent, not read': KEEPS + "keeps.failed = 'Hatchling couldn\u2019t read the agent\u2019s inbox.'; app.navigate('library', 'inbox');",
    **{f'demo, {scenario}': f"return app.run({{ type: 'demo.scenario', scenario: '{scenario}' }}, true).then(() => {{ app.navigate('chat', 'main'); {then} }});" for scenario, then in (
        ('purchase', ''), ('interrupted', ''), ('stalled', ''), ('fix-ci', "app.ui.contextOpen = true; app.ui.contextTab = 'activity'; app.render();"),
        ('browser-watch', "app.openBrowser(app.state.messages.findLast(message => message.kind === 'browser').taskId);"))},
    'a message not sent': "app.adapter.chatSession.preview('send-failed', 'main'); app.navigate('chat', 'main'); app.delivery.enqueue('main', 'Words to send', []); app.render(); return (async () => { while (!document.querySelector('main').textContent.includes('Not sent')) await new Promise(requestAnimationFrame); })();",
    'a message waiting': "app.adapter.chatSession.preview('offline', 'main'); app.navigate('chat', 'main'); app.delivery.enqueue('main', 'Words to send later', []); app.render();",
}
# The answer to a card is held, as a broker's is on its way, until the test gives it.
# The rail's buttons that share a part of the page with another, and those not whole in sight and to be pressed once they're gone to.
# The pages scroll for that, in the rail, and nothing it's in: a mouse or a finger can't move the page behind it. The
# bell is whole in sight before anything is gone to and wherever the pages are, and nothing cuts the ring of what has
# the keyboard.
RAIL = """() => {
    const pages = document.querySelector('.rail-primary'), rail = document.querySelector('.icon-rail'), bell = document.querySelector('#rail-notifications');
    pages.scrollTop = rail.scrollTop = 0;
    const buttons = [...document.querySelectorAll('.icon-rail > button, .rail-primary > button, .rail-bottom > button, .rail-bottom > .rail-more > summary')];
    const place = node => node.getBoundingClientRect();
    const shown = node => { const [a, b] = [place(node), node.parentElement === pages ? place(pages) : { top: 0, bottom: innerHeight }]; return { left: a.left, right: a.right, top: Math.max(a.top, b.top), bottom: Math.min(a.bottom, b.bottom) }; };
    const isWhole = node => { const { left, top, right, bottom } = place(node); return top >= 0 && bottom <= innerHeight && [[left + right, top * 2 + 4], [left + right, top + bottom], [left + right, bottom * 2 - 4]].every(([x, y]) => node.contains(document.elementFromPoint(x / 2, y / 2))); };
    const isCut = node => {
        const { outlineStyle, outlineWidth, outlineOffset } = getComputedStyle(node), by = parseFloat(outlineWidth) + parseFloat(outlineOffset);
        const { left, top, right, bottom } = place(node), box = node.parentElement === pages ? pages : rail, edge = place(box), from = edge.left + box.clientLeft;
        return outlineStyle === 'none' || left - by < from || right + by > from + box.clientWidth || top - by < edge.top || bottom + by > edge.bottom;
    };
    let isBell = isWhole(bell);
    const name = node => node.ariaLabel ?? node.id;
    const over = buttons.flatMap((one, at) => buttons.slice(at + 1).filter(other => { const [a, b] = [shown(one), shown(other)]; return a.left < b.right && b.left < a.right && Math.max(a.top, b.top) < Math.min(a.bottom, b.bottom); }).map(other => `${name(one)} and ${name(other)}`));
    const away = [], cut = [];
    for (const node of buttons) {
        node.focus();
        isBell &&= isWhole(bell);
        if (document.activeElement !== node || !isWhole(node))
            away.push(name(node));
        if (isCut(node))
            cut.push(name(node));
    }
    return { buttons: buttons.length, stays: place(rail).top === 0 && rail.scrollTop === 0, bell: isBell, over, away, cut };
}"""
# How many lines high each title on the Notifications page is.
TITLES = """() => [...document.querySelectorAll('.notification-words > strong')].map(node => Math.round(node.getBoundingClientRect().height / parseFloat(getComputedStyle(node).lineHeight)))"""
HELD = """() => {
    const port = window.__app.approvals.port, respond = port.respond.bind(port);
    port.respond = attempt => new Promise(done => { window.__answer = () => done(respond(attempt)); });
}"""
# Cards of the test's own, the newest first, as a broker's are: `__ask` brings one, or a new revision of one, and what's answered is in `__answers`.
ASKED = """() => {
    const app = window.__app, port = app.approvals.port;
    let asked = [];
    window.__answers = [];
    port.getSnapshot = () => asked;
    port.respond = async attempt => {
        window.__answers.push([attempt.requestId, attempt.decision, attempt.keep ?? null]);
        asked = asked.filter(request => request.id !== attempt.requestId);
        return { state: 'accepted', detail: '' };
    };
    window.__ask = ({ id, revision = 1, times = 1, ...more }) => {
        const request = { id, revision, chatId: 'reference', threadId: '', kind: 'tool', title: `Read the page ${id}?`, description: 'Before it goes on.', resource: 'page', detail: 'Once, or for a day.', scopes: ['once', 'task', 'day'], status: 'pending', time: '9:42 am', report: '', fields: [{ label: 'Site', value: `${id}.example.test`, source: 'broker' }, { label: 'Why', value: 'To check the last frost date before I say when to plant. '.repeat(times), source: 'agent' }], ...more };
        asked = asked.some(other => other.id === id) ? asked.map(other => other.id === id ? request : other) : [request, ...asked];
        app.render();
    };
    window.__card = () => document.querySelector('[data-task-approval]')?.dataset.taskApproval ?? null;
}"""
# Another card comes as the owner is about to press one of the first's answers: whatever is under the finger then is pressed.
SWAPPED = """([decision, times]) => {
    const box = document.querySelector(`#approval-${decision}-first`).getBoundingClientRect();
    window.__ask({ id: 'second', times });
    const under = document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2);
    under?.dispatchEvent(new MouseEvent('click', { bubbles: true }));
    return [window.__card(), window.__answers];
}"""
# The first card is answered with two presses, the second as soon as the next card is in its place, and once more when it has been there a while.
PRESSED_TWICE = """async () => {
    const press = () => document.querySelector('[data-task-approval] [id^=approval-once-]').click(), wait = time => new Promise(done => setTimeout(done, time));
    press();
    while (window.__card() !== 'second')
        await wait(5);
    press();
    await wait(50);
    const soon = window.__answers.map(([id]) => id);
    await wait(550);
    press();
    await wait(50);
    return [soon, window.__answers.map(([id]) => id)];
}"""
# How much of a card can be read and used, scrolled as far as it goes: the lines never wholly in sight, the answers never in reach, and whether the message box is.
REACHED = """() => {
    const find = sought => document.querySelector(sought), dock = find('.task-approval-dock'), view = find('.chat-view'), foot = find('.task-approval-foot'), input = find('#message-input');
    const inSight = (box, element) => box.top >= -1 && box.bottom <= innerHeight + 1 && [box.top + 2, box.bottom - 2].every(y => { const there = document.elementFromPoint(box.left + Math.min(box.width / 2, 40), y); return there !== null && element.contains(there) && (element === foot || !foot.contains(there) || foot.contains(element)); });
    const lines = [], walk = document.createTreeWalker(find('.task-approval-card'), NodeFilter.SHOW_TEXT);
    for (let node = walk.nextNode(); node; node = walk.nextNode()) {
        if (foot.contains(node) || !node.parentElement.checkVisibility() || node.parentElement.closest('details:not([open]) > :not(summary)'))
            continue;
        const range = document.createRange();
        range.selectNodeContents(node);
        [...range.getClientRects()].forEach((box, place) => { if (box.width > 4) lines.push({ range, place, words: node.data.slice(0, 40) }); });
    }
    let answers = [...document.querySelectorAll('.task-approval-actions button')], unread = lines, isInput = false;
    for (const far of [0, view.scrollHeight]) {
        view.scrollTop = far;
        isInput ||= inSight(input.getBoundingClientRect(), input);
        for (let top = 0; top <= dock.scrollHeight; top += 5) {
            dock.scrollTop = top;
            unread = unread.filter(({ range, place }) => { const box = range.getClientRects()[place]; return box === undefined || !inSight(box, dock); });
            answers = answers.filter(answer => !inSight(answer.getBoundingClientRect(), answer));
        }
    }
    return { lines: lines.length > 5, unread: unread.map(({ words }) => words), answers: answers.map(answer => answer.textContent), input: isInput };
}"""
# Where the words are, and whether it says there's more of them.
READ_TO = "() => [document.querySelector('.task-approval-dock').scrollTop, document.querySelector('.task-approval-more').checkVisibility({ visibilityProperty: true })]"
# Whether what has the keyboard can be seen, and isn't behind something else.
IN_SIGHT = "() => { const box = document.activeElement.getBoundingClientRect(); return document.activeElement.contains(document.elementFromPoint(box.left + 9, box.bottom - 3)); }"
# A broker's side of the channel, in the page: it keeps what it said and was told in the window's name, so a page that's loaded again is told all of it again. `__card` is the memory card on a revision, one memory as plain fields and several as items, as the broker sends it.
BROKER = """(() => {
    const kept = () => JSON.parse(window.name || '{"said":[],"told":[]}'), keep = change => { const all = kept(); change(all); window.name = JSON.stringify(all); };
    window.WebSocket = class extends EventTarget {
        constructor() { super(); window.__broker = this; setTimeout(() => this.dispatchEvent(new Event('open'))); }
        say(frame) { this.dispatchEvent(new MessageEvent('message', { data: JSON.stringify(frame) })); }
        async send(text) {
            const frame = JSON.parse(text);
            if (frame.type === 'hello')
                this.say((await import('/app/adapters/live/fixtures.js')).SAMPLE_WELCOME);
            if (frame.type === 'subscribe') {
                kept().said.forEach(event => this.say(event));
                window.__listening = true;
            }
            if (frame.action?.action === 'decide')
                keep(all => all.told.push([frame.action.revision, frame.action.decision, frame.action.keep ?? null]));
        }
        close() {}
    };
    window.__told = () => kept().told;
    window.__forget = () => keep(all => all.said.shift());
    window.__card = (revision, ...memories) => {
        const items = memories.map(value => ({ fields: [{ label: 'What it would remember', value, source: 'agent' }, { label: 'What it is', value: 'Something about you.', source: 'broker' }] })), operation = { label: 'Operation', value: 'Keep it in your memory.', source: 'broker' }, alone = items.length === 1;
        const body = { kind: 'confirmation', confirmation_id: 'keep', revision, chat_id: 'local', summary: alone ? 'Remember this about you?' : `Remember these ${items.length} things?`, expires_at: null, digest: 'd'.repeat(64), grant_key: null, scopes: ['once'], approve: alone ? 'Remember it' : 'Remember them', fields: [operation, ...alone ? items[0].fields : []], items: alone ? [] : items };
        const event = { type: 'event', seq: revision, ts: '2026-12-23T09:00:00Z', body };
        keep(all => all.said.push(event));
        window.__broker.say(event);
    };
})()"""
# What a screen reader would hear of the cards that wait.
HEARD = """() => {
    const heard = window.__heard = [];
    new MutationObserver(changes => { for (const change of changes) for (const node of change.addedNodes) heard.push(node.textContent); })
        .observe(document.querySelector('#waiting-cards'), { childList: true, subtree: true, characterData: true });
}"""


class Quiet(SimpleHTTPRequestHandler):
    def log_message(self, *args):
        pass


class Host(Quiet):
    """The built app, served as hatchling-host serves it to an address with no key."""
    locked = False

    def do_GET(self):
        if self.path != '/hatchling-locked':
            return super().do_GET()
        said = json.dumps({'locked': self.locked}).encode()
        self.send_response(200)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(said)))
        self.end_headers()
        self.wfile.write(said)


class AccessibilityTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.playwright = sync_playwright().start()
        executable = os.environ.get('CHROMIUM_PATH') or shutil.which('chromium') or shutil.which('chromium-browser')
        cls.browser = cls.playwright.chromium.launch(**({'executable_path': executable} if executable else {}), headless=True, args=['--no-sandbox'])
        html = (ROOT / 'dist' / 'hatchling-standalone.html').read_text(encoding='utf-8')
        if html.count(MADE) != 1:
            raise AssertionError('the app is made somewhere else now')
        cls.html = html.replace(MADE, 'window.__app = app;\n' + MADE)
        cls.axe = AXE.read_text(encoding='utf-8')

    @classmethod
    def tearDownClass(cls):
        cls.browser.close()
        cls.playwright.stop()

    def start(self, width=1400, height=900, theme='dark'):
        # The page's policy names its script by hash, and this one was changed to be reached.
        self.context = self.browser.new_context(viewport={'width': width, 'height': height}, color_scheme=theme, reduced_motion='reduce', bypass_csp=True)
        self.addCleanup(self.context.close)
        self.page = self.context.new_page()
        self.page.set_default_timeout(6000)
        self.page.on('pageerror', lambda error: self.errors.append(str(error)))

    def open(self, width=1400, height=900, theme='dark'):
        self.start(width, height, theme)
        self.page.set_content(self.html, wait_until='domcontentloaded', timeout=30000)
        self.page.wait_for_function("() => document.querySelector('#message-input') !== null")
        self.page.evaluate('theme => { window.__app.adapter.state.settings.theme = theme; window.__app.render(); }', theme)

    def setUp(self):
        self.errors = []

    def tearDown(self):
        self.assertEqual(self.errors, [])

    def reach(self, state, wide=True):
        self.page.evaluate(CLEAR, [wide])
        try:
            self.page.evaluate('() => { const app = window.__app;' + STATES[state] + '}')
        except PlaywrightError as error:
            raise AssertionError(f"'{state}' can't be reached: {error}") from error
        self.page.wait_for_timeout(60)

    # Each page, by axe-core.

    def check_pages(self, theme, width, height):
        self.open(width, height, theme)
        self.page.evaluate('source => { (0, eval)(source); }', self.axe)
        found = {}
        for state in STATES:
            # One that can't be reached is said with the rest, and doesn't hide those after it.
            try:
                self.reach(state, width > 800)
            except AssertionError as error:
                found[state] = [str(error)]
                continue
            wrong = self.page.evaluate(SEVERE) + self.page.evaluate(NAMES)
            if wrong:
                found[state] = wrong
        self.assertEqual(found, {}, json.dumps(found, indent=1))

    def test_every_page_dark_on_a_desktop(self):
        self.check_pages('dark', 1400, 900)

    def test_every_page_light_on_a_desktop(self):
        self.check_pages('light', 1400, 900)

    def test_every_page_dark_on_a_phone(self):
        self.check_pages('dark', 390, 844)

    def test_every_page_light_on_a_phone(self):
        self.check_pages('light', 390, 844)

    def test_the_pages_beside_the_app(self):
        """The Machine view, and what's said in the app's place when it has no key, or is locked."""
        base = self.served()
        machine = """async verdicts => {
            const { render } = await import('/app/machine/view.js'), at = '2026-12-22T10:00:00Z';
            render(document.getElementById('app'), { connection: 'live', detail: '', broker: { version: '1.0.0', startedAt: at, uptimeSecs: 90 }, cells: [{ cell_id: 'cell-1', kind: 'agent', started_at: at, limits: {} }], sessions: [{ connection: 'c1', socket: 'ui', opened_at: at }], egress: verdicts.map(verdict => ({ at, cell_id: 'cell-1', destination: 'example.test:443', verdict })) });
        }"""
        decided = ['allowed', 'policy', 'failed']
        found = {}
        for theme in ('dark', 'light'):
            for width in (1400, 390):
                for name, page in (('the machine', 'machine'), ('locked', 'index'), ('no key', 'index')):
                    Host.locked = name == 'locked'
                    self.start(width, 900, theme)
                    self.page.goto(f'{base}/{page}.html')
                    # Each page's own last drawing: with no key the machine's page draws once, and the app says so once. What's in the file before its script runs is neither.
                    self.page.wait_for_function('sought => document.querySelector(sought) !== null', arg='.machine-header' if page == 'machine' else '.address-notice')
                    if page == 'machine':
                        self.page.evaluate(machine, decided)
                    else:
                        self.page.evaluate('theme => { document.documentElement.dataset.theme = theme; }', theme)
                    self.page.evaluate('source => { (0, eval)(source); }', self.axe)
                    wrong = self.page.evaluate(SEVERE)
                    if wrong:
                        found[f'{name}, {theme}, {width}'] = wrong
                    if name == 'the machine':
                        # A table wider than the page is scrolled by the keyboard, also once it's drawn anew.
                        self.tab_to('#machine-egress-table')
                        self.page.evaluate(machine, decided)
                        self.assertEqual(self.focused(), 'machine-egress-table')
                        # One that empties goes, and hands the keyboard to its heading.
                        self.page.evaluate(machine, [])
                        self.assertEqual(self.focused(), 'machine-egress-title')
                        self.marked('the heading of a table that emptied')
        self.assertEqual(found, {}, json.dumps(found, indent=1))

    def test_the_notice_in_the_app_s_place_stays(self):
        """An address with no key never gets the made-up workspace: not by another size, another theme, another address or a key."""
        base = self.served()
        for locked, title in ((True, 'Hatchling is locked'), (False, 'This address needs its key')):
            Host.locked = locked
            self.start()
            # Something the made-up workspace said, there before any of the page's own scripts has run.
            self.page.add_init_script("document.addEventListener('readystatechange', () => { document.querySelector('#toast-root').textContent = 'Saved'; }, { once: true })")
            self.page.goto(f'{base}/index.html')
            self.page.wait_for_function("() => document.querySelector('.address-notice') !== null")
            self.assertEqual(self.page.evaluate("() => [document.title, document.activeElement.className, document.querySelector('#toast-root').textContent]"), [f'{title} — hatchling', 'address-notice', ''])
            heard = "event => { window.__heard = new Promise(done => addEventListener(event, () => done(), { once: true })); }"
            for change, event in ((lambda: self.page.set_viewport_size({'width': 700, 'height': 800}), 'resize'), (lambda: self.page.evaluate("() => { location.hash = '#library'; }"), 'hashchange'), (lambda: self.page.keyboard.press('Control+k'), 'keyup'), (lambda: self.page.emulate_media(color_scheme='light'), None)):
                if event:
                    self.page.evaluate(heard, event)
                change()
                # The app hears it before this does, and draws in the next frame at the latest.
                self.page.evaluate("async () => { await window.__heard; for (let frame = 0; frame < 2; frame += 1) await new Promise(requestAnimationFrame); }")
                self.assertEqual(self.page.evaluate("() => [document.querySelector('#app h1').textContent, document.querySelectorAll('#app > *').length, document.querySelector('dialog[open], #message-input, .call-dock')]"), [title, 1, None])

    def test_an_app_that_has_ended_draws_nothing_more(self):
        self.open()
        self.assertEqual(self.page.evaluate("() => { const app = window.__app, root = document.querySelector('#app'); app.dispose(); root.replaceChildren('Hatchling is locked'); app.render(); return root.innerHTML; }"), 'Hatchling is locked')

    def served(self):
        server = ThreadingHTTPServer(('127.0.0.1', 0), partial(Host, directory=str(ROOT / 'dist')))
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        return f'http://127.0.0.1:{server.server_address[1]}'

    def test_axe_core_is_not_in_what_is_built(self):
        self.assertIn('axe v', self.axe[:40])
        held = [str(path) for path in (ROOT / 'dist').rglob('*') if path.is_file() and any(mark in path.read_bytes() for mark in (b'/*! axe v', b'Deque Systems'))]
        self.assertEqual(held, [])

    # The keyboard alone.

    def tab_to(self, sought, back=False):
        for _ in range(250):
            self.page.keyboard.press('Shift+Tab' if back else 'Tab')
            if self.page.evaluate('sought => document.activeElement.matches(sought)', sought):
                return self.marked(sought)
        self.fail(f'the keyboard never came to {sought}')

    def marked(self, sought):
        """What has the keyboard is in sight, and looks different: its outline or shadow, or that of what's around it."""
        looks = self.page.evaluate("""() => {
            const active = document.activeElement, around = [];
            for (let node = active; node && around.length < 3; node = node.parentElement)
                around.push(node);
            const look = () => around.map(node => { const { outlineStyle, outlineWidth, outlineColor, boxShadow } = getComputedStyle(node); return [outlineStyle === 'none' ? '' : `${outlineStyle} ${outlineWidth} ${outlineColor}`, boxShadow]; });
            const box = active.getBoundingClientRect(), focused = look();
            active.blur();
            const plain = look();
            active.focus({ preventScroll: true });
            return { focused, plain, seen: box.width > 0 && box.height > 0 && box.bottom > 0 && box.top < innerHeight && box.right > 0 && box.left < innerWidth && active.checkVisibility({ opacityProperty: true }) };
        }""")
        self.assertNotEqual(looks['focused'], looks['plain'], f'{sought} looks the same with the keyboard on it')
        self.assertTrue(looks['seen'], f'{sought} has the keyboard, out of sight')

    def focused(self):
        return self.page.evaluate('() => document.activeElement.dataset.focusName || document.activeElement.id || document.activeElement.className || document.activeElement.localName')

    def redraw(self):
        self.page.evaluate('() => window.__app.render()')

    def ask(self, scenario, chat='reference'):
        self.page.evaluate('([scenario, chat]) => { window.__app.approvals.port.preview(scenario, chat); window.__app.render(); }', [scenario, chat])
        self.settle()

    def settle(self):
        """An answer counts once it has stood where it is for half a second."""
        self.page.wait_for_timeout(600)

    def long_chat(self, times=[8 + at % 40 for at in range(600)]):
        # Said before the chat is opened: one that grew as it was open is drawn whole for longer.
        self.open()
        self.page.evaluate("""times => {
            const app = window.__app, all = app.adapter.state.messages, one = all.find(message => message.kind === 'text');
            times.forEach((many, at) => all.push({ ...one, id: `long-${at}`, chatId: 'main', role: at % 2 ? 'agent' : 'user', text: `Message ${at}. `.repeat(many) }));
            app.navigate('chat', 'main');
        }""", times)
        return self.page.locator('[data-message-id]'), self.page.locator('.chat-scroll')

    def test_183_a_long_chat_draws_only_what_is_near_and_holds_its_place(self):
        # A redraw made every message anew: 3.3 seconds for 1,500 of them (#1407).
        rows, stream = self.long_chat()
        expect(rows).to_have_count(40)
        self.assertLess(stream.evaluate('box => box.scrollHeight - box.scrollTop - box.clientHeight'), 2)
        # An old one, reached: up from there and down to the end, what's in sight moves by what was scrolled and by nothing else.
        self.assertTrue(self.page.evaluate("() => { const row = window.__app.showMessage('long-300'); row?.scrollIntoView({ block: 'center', behavior: 'instant' }); return row !== null; }"))
        expect(self.page.locator('.jump-to-latest')).to_be_visible()
        walked = self.page.evaluate("""async () => {
            const box = () => document.querySelector('.chat-scroll'), all = () => [...document.querySelectorAll('[data-message-id]')];
            const drawn = () => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(() => requestAnimationFrame(done))));
            let worst = 0;
            const same = box();
            const walk = async (way, until) => {
                for (let step = 0; step < 400 && document.querySelector(until); step += 1) {
                    const before = box().scrollTop, top = box().getBoundingClientRect().top, row = all().find(item => item.getBoundingClientRect().bottom > top + 200), was = row.getBoundingClientRect().top;
                    box().scrollTop += way * 700;
                    const went = box().scrollTop - before;
                    await drawn();
                    const now = all().find(item => item.dataset.messageId === row.dataset.messageId);
                    worst = Math.max(worst, now ? Math.abs(now.getBoundingClientRect().top - was + went) : Infinity);
                }
            };
            await drawn();
            await walk(-1, '#chat-earlier');
            const first = all()[0].dataset.messageId;
            await walk(1, '#chat-later');
            // Drawn anew, what's far from here goes, and what's here stays.
            const isSame = same === box(), was = all().at(-1).getBoundingClientRect().top;
            window.__app.render();
            return { isSame, most: all().length, moved: Math.abs(all().at(-1).getBoundingClientRect().top - was), worst, first, isFirst: first === window.__app.state.messages.find(message => message.chatId === 'main').id, last: all().at(-1).dataset.messageId };
        }""")
        self.assertLessEqual(walked['most'], 160)
        self.assertLess(walked['worst'], 2)
        self.assertLess(walked['moved'], 2)
        self.assertTrue(walked['isSame'], 'more is added to the chat that is there')
        self.assertEqual((walked['isFirst'], walked['last']), (True, 'long-599'))
        # From far up, the way to the latest draws them.
        self.page.evaluate("() => window.__app.showMessage('long-10').scrollIntoView({ block: 'center', behavior: 'instant' })")
        self.page.locator('.jump-to-latest').click()
        self.page.wait_for_function("() => { const box = document.querySelector('.chat-scroll'); return box.scrollHeight - box.scrollTop - box.clientHeight < 2 && !document.querySelector('#chat-later'); }")
        expect(rows).to_have_count(40)
        # Without scrolling: a button, which stays in sight while it has the keyboard, and takes it to the first of what comes.
        more = self.page.locator('#chat-earlier')
        more.focus()
        self.page.evaluate("() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)))")
        expect(rows).to_have_count(40)
        expect(more).to_be_in_viewport()
        self.page.keyboard.press('Enter')
        first = self.page.locator('[data-message-id="long-520"]')
        expect(first).to_be_focused()
        expect(first).to_be_in_viewport()
        # And the keys for either end of the chat, not of what's drawn of it.
        self.page.keyboard.press('Home')
        self.assertEqual(stream.evaluate('box => box.scrollTop'), 0)
        expect(rows.first).to_be_focused()
        expect(self.page.locator('#chat-earlier')).to_have_count(0)
        self.page.keyboard.press('End')
        expect(self.page.locator('[data-message-id="long-599"]')).to_be_focused()
        expect(self.page.locator('.jump-to-latest')).to_be_hidden()

    def test_184_what_the_owner_does_in_a_long_chat_outlasts_more_of_it(self):
        rows, stream = self.long_chat()
        # Words selected stay selected as more is added above them.
        self.page.evaluate("() => getSelection().selectAllChildren([...document.querySelectorAll('.bubble')].at(-2))")
        said = self.page.evaluate('() => getSelection().toString()')
        self.assertTrue(said.startswith('Message 59'))
        stream.hover()
        while rows.count() < 120:
            self.page.mouse.wheel(0, -900)
            self.page.evaluate("() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)))")
        self.assertEqual(self.page.evaluate('() => getSelection().toString()'), said)
        # Left a little above its end, it doesn't grow with all that's said, nor is anything moved.
        self.page.locator('.jump-to-latest').click()
        self.page.wait_for_function("() => { const box = document.querySelector('.chat-scroll'); return box.scrollHeight - box.scrollTop - box.clientHeight < 2; }")
        kept = self.page.evaluate("""() => {
            const app = window.__app, all = app.adapter.state.messages, box = () => document.querySelector('.chat-scroll');
            box().scrollTop -= 300;
            app.render();
            const seen = [...document.querySelectorAll('[data-message-id]')].find(row => row.getBoundingClientRect().bottom > box().getBoundingClientRect().top + 100), was = seen.getBoundingClientRect().top;
            for (let at = 600; at < 1200; at += 1)
                all.push({ ...all.at(-1), id: `long-${at}` });
            app.render();
            app.render();
            const now = document.querySelector(`[data-message-id="${seen.dataset.messageId}"]`);
            return [document.querySelectorAll('[data-message-id]').length, Math.abs(now.getBoundingClientRect().top - was)];
        }""")
        self.assertLessEqual(kept[0], 160)
        self.assertLess(kept[1], 2)
        # What Search finds far up is shown, and has the keyboard.
        self.page.evaluate("() => { window.__app.adapter.state.messages.find(message => message.id === 'long-77').text = 'The zanzibar one'; window.__app.openSearch(); }")
        self.page.locator('#workspace-search').fill('zanzibar')
        self.page.locator('.search-results [role="option"]').first.click()
        found = self.page.locator('[data-message-id="long-77"]')
        expect(found).to_be_focused()
        expect(found).to_be_in_viewport()
        self.page.evaluate('() => window.__app.render()')
        expect(found).to_be_focused()
        expect(found).to_be_in_viewport()

    def test_185_a_very_tall_window_is_filled_and_settles(self):
        # Each redraw cut one end to draw the other, for ever.
        self.long_chat([1] * 600)
        self.page.set_viewport_size({'width': 1280, 'height': 4700})
        self.page.wait_for_function("() => { const box = document.querySelector('.chat-scroll'); return box.clientHeight > 3500 && box.scrollHeight >= 1.9 * box.clientHeight; }")
        drawn = self.page.evaluate("""async () => {
            window.__app.showMessage('long-300').scrollIntoView({ block: 'center', behavior: 'instant' });
            const counts = [];
            for (let frame = 0; frame < 20; frame += 1) {
                await new Promise(done => requestAnimationFrame(done));
                counts.push(document.querySelectorAll('[data-message-id]').length);
            }
            return counts;
        }""")
        self.assertEqual(len(set(drawn[10:])), 1, drawn)
        expect(self.page.locator('[data-message-id="long-300"]')).to_be_in_viewport()

    def test_186_home_goes_to_the_very_top_of_a_chat_that_is_only_a_little_long(self):
        rows, stream = self.long_chat([8] * 45)
        # Its first words in sight are drawn at the top too, and don't hold it there.
        more = self.page.locator('#chat-earlier')
        more.focus()
        expect(more).to_be_in_viewport()
        self.page.keyboard.press('Home')
        expect(more).to_have_count(0)
        expect(rows.first).to_be_focused()
        self.assertEqual(stream.evaluate('box => box.scrollTop'), 0)

    def test_187_a_message_opened_from_the_very_top_draws_only_what_is_around_it(self):
        # Nothing held the place at the top, so all there was between was drawn: ten seconds for 1,500 messages.
        rows, stream = self.long_chat()
        stream.focus()
        self.page.keyboard.press('Home')
        expect(rows.first).to_be_focused()
        self.page.evaluate("() => window.__app.navigate('goals')")
        self.page.evaluate("() => { window.__app.navigate('chat', 'main'); window.__app.showMessage('long-500').scrollIntoView({ block: 'center', behavior: 'instant' }); }")
        expect(self.page.locator('[data-message-id="long-500"]')).to_be_in_viewport()
        self.assertLess(rows.count(), 160)

    def test_188_who_was_just_above_the_end_comes_back_to_the_end(self):
        rows, stream = self.long_chat()
        stream.evaluate('box => { box.scrollTop -= 30; }')
        self.page.wait_for_function("() => window.__app.chatPlaces.sight('chat-main').top !== null")
        self.page.evaluate("""() => {
            const app = window.__app, all = app.adapter.state.messages, one = all.at(-1);
            app.navigate('goals');
            for (let at = 0; at < 300; at++)
                all.push({ ...one, id: `after-${at}` });
            app.navigate('chat', 'main');
        }""")
        expect(rows.last).to_have_attribute('data-message-id', 'after-299')
        self.assertLess(stream.evaluate('box => box.scrollHeight - box.scrollTop - box.clientHeight'), 2)

    def test_a_chat_is_answered(self):
        self.open()
        self.page.evaluate("() => { window.__app.navigate('chat', 'main'); document.activeElement.blur(); }")
        self.tab_to('#message-input')
        self.page.keyboard.type('Keep Sunday open')
        self.page.keyboard.press('ArrowLeft')
        self.redraw()
        self.assertEqual(self.page.evaluate('() => [document.activeElement.id, document.activeElement.value, document.activeElement.selectionStart]'), ['message-input', 'Keep Sunday open', 15])
        self.page.keyboard.press('Enter')
        self.page.wait_for_function("() => window.__app.state.messages.some(message => message.chatId === 'main' && message.text === 'Keep Sunday open')")
        self.redraw()
        self.assertEqual(self.page.evaluate('() => [document.activeElement.id, document.activeElement.value]'), ['message-input', ''])

    def test_a_choice_is_made(self):
        self.open()
        self.page.evaluate("""() => {
            window.__app.adapter.state.messages.push({ id: 'asked', chatId: 'reference', time: '9:42 am', source: null, reaction: null, kind: 'choice', role: 'agent', text: 'Which day?', options: ['Saturday', 'Sunday'], selected: null });
            window.__app.render();
        }""")
        self.tab_to('.choice-button[aria-label=Sunday]', back=True)
        self.redraw()
        self.assertEqual(self.page.evaluate('() => document.activeElement.textContent'), 'Sunday')
        self.page.keyboard.press('Space')
        self.page.wait_for_function("() => window.__app.state.messages.find(message => message.id === 'asked').selected === 'Sunday'")
        self.assertEqual(self.focused(), 'message-input')

    def test_a_card_is_approved_and_refused(self):
        for decision, key, status in (('once', 'Enter', 'allowed-once'), ('deny', 'Space', 'denied')):
            for width in (1400, 390):
                self.open(width)
                self.page.evaluate(HELD)
                self.ask('network')
                self.tab_to(f'[id^=approval-{decision}-]')
                self.redraw()
                self.assertTrue(self.focused().startswith(f'approval-{decision}-'), self.focused())
                self.page.keyboard.press(key)
                # Its buttons are off while the answer is on its way: the card has the keyboard.
                self.page.wait_for_function("() => document.querySelector('[data-task-approval]').ariaBusy === 'true'")
                for _ in range(2):
                    self.assertTrue(self.focused().startswith('task-approval-'), self.focused())
                    self.marked('the card')
                    self.redraw()
                self.page.evaluate('() => window.__answer()')
                self.page.wait_for_function("() => document.querySelector('[data-task-approval]') === null")
                self.assertEqual(self.page.evaluate('() => window.__app.approvals.requests[0].status'), status)
                self.assertEqual(self.focused(), 'message-input')

    def test_the_next_card_has_the_keyboard_and_not_its_answer(self):
        self.open()
        self.ask('multiple')
        first = self.page.evaluate("() => document.querySelector('[data-task-approval]').dataset.taskApproval")
        self.tab_to('[id^=approval-deny-]')
        self.page.keyboard.press('Enter')
        self.page.wait_for_function("first => document.querySelector('[data-task-approval]').dataset.taskApproval !== first", arg=first)
        self.redraw()
        self.assertEqual(self.page.evaluate("() => document.activeElement.matches('[data-task-approval]')"), True, self.focused())
        self.marked('the next card')
        # The same key once more was meant for the first.
        self.page.keyboard.press('Enter')
        self.assertEqual(self.page.evaluate('() => window.__app.approvals.pending().length'), 1)

    def test_a_press_meant_for_one_card_answers_no_other(self):
        for width, height in ((1280, 800), (390, 844), (390, 664)):
            for times in (1, 12):
                for decision in ('once', 'deny'):
                    with self.subTest(width=width, height=height, times=times, decision=decision):
                        self.open(width, height)
                        self.page.evaluate(ASKED)
                        self.page.evaluate("() => window.__ask({ id: 'first' })")
                        self.page.wait_for_timeout(60)
                        card, answers = self.page.evaluate(SWAPPED, [decision, times])
                        # The first stays, and is what an answer goes to: its own, or none if they moved.
                        self.assertEqual(card, 'first')
                        self.assertIn(answers, ([], [['first', decision, None]]))
                self.open(width, height)
                self.page.evaluate(ASKED)
                self.page.evaluate("times => { window.__ask({ id: 'second', times }); window.__ask({ id: 'first' }); }", times)
                self.page.wait_for_timeout(600)
                self.page.locator('#previous-task-approval').click()
                self.assertEqual(self.page.evaluate('() => window.__card()'), 'first')
                self.page.wait_for_timeout(600)
                self.assertEqual(self.page.evaluate(PRESSED_TWICE), [['first'], ['first', 'second']])

    def test_a_key_held_down_or_pressed_twice_answers_one_card(self):
        for held in (True, False):
            self.open()
            self.page.evaluate(ASKED)
            self.page.evaluate("() => { window.__ask({ id: 'first' }); window.__ask({ id: 'second' }); document.querySelector('#approval-once-first').focus(); }")
            self.page.wait_for_timeout(600)
            for _ in range(8):
                self.page.keyboard.down('Enter')
                if not held:
                    self.page.keyboard.up('Enter')
                self.page.wait_for_timeout(100)
            self.page.keyboard.up('Enter')
            self.assertEqual(self.page.evaluate('() => window.__answers.map(([id]) => id)'), ['first'])
        # One that was held down as the keyboard came to an answer isn't an answer.
        self.page.evaluate("() => document.querySelector('.task-approval-card').focus()")
        self.page.keyboard.down('Enter')
        self.page.evaluate("() => document.querySelector('#approval-once-second').focus()")
        self.page.keyboard.down('Enter')
        self.page.keyboard.up('Enter')
        self.assertEqual(self.page.evaluate('() => window.__answers.length'), 1)
        self.page.keyboard.press('Enter')
        self.assertEqual(self.page.evaluate('() => window.__answers.length'), 2)

    def test_see_more_keeps_the_keyboard_and_gives_it_to_the_last_message(self):
        self.open(1400, 700)
        self.page.evaluate("() => { document.querySelector('.chat-scroll').scrollTop = 0; }")
        jump = self.page.locator('#jump-to-latest')
        expect(jump).to_be_visible()
        jump.focus()
        for _ in range(2):
            self.redraw()
            self.assertEqual(self.focused(), 'jump-to-latest')
        self.page.keyboard.press('Enter')
        expect(jump).to_be_hidden()
        self.assertEqual(self.focused(), 'last-message')
        self.redraw()
        self.assertEqual(self.focused(), 'last-message')
        # Pressed once more, the key sends nothing and presses nothing.
        said = self.page.locator('.message-row').count()
        self.page.keyboard.press('Enter')
        self.assertEqual((self.focused(), self.page.locator('.message-row').count()), ('last-message', said))
        # A control of the last message keeps the keyboard when that's no longer the last.
        copy = self.page.locator('.message-row').last.locator('[aria-label^="Copy message"]')
        copy.focus()
        held = "() => { const { activeElement: on } = document; return [on.ariaLabel, on.closest('[data-message-id]')?.dataset.messageId]; }"
        before = self.page.evaluate(held)
        self.assertRegex(before[0], '^Copy message')
        self.page.evaluate("() => { void window.__app.run({ type: 'chat.send', chatId: window.__app.ui.chatId, text: 'And another.' }); }")
        self.page.wait_for_function("said => document.querySelectorAll('.message-row').length > said", arg=said)
        self.redraw()
        self.assertEqual(self.page.evaluate(held), before)

    def test_the_librarys_pages_start_at_their_top_and_its_search_ends_as_it_is_left(self):
        self.open(1000, 420)
        go = "([route, detail]) => window.__app.navigate(route, detail)"
        top = "() => document.querySelector('#main').scrollTop"
        sought = "() => document.querySelector('#library-search').value"
        self.page.evaluate(go, ['library', 'all'])
        self.page.evaluate("() => { document.querySelector('#main').scrollTop = 60; }")
        self.assertEqual(self.page.evaluate(top), 60)
        self.redraw()
        self.assertEqual(self.page.evaluate(top), 60)
        self.page.evaluate(go, ['library', 'documents'])
        self.assertEqual(self.page.evaluate(top), 0)
        for leave in ("() => document.querySelector('#rail-goals').click()", "() => { location.hash = '#goals'; }"):
            self.page.evaluate(go, ['library', 'all'])
            self.page.locator('#library-search').fill('budget')
            self.page.evaluate(go, ['library', 'documents'])
            self.assertEqual(self.page.evaluate(sought), 'budget')
            self.page.evaluate(leave)
            self.page.wait_for_function("() => document.querySelector('.goals-page') !== null")
            self.page.evaluate(go, ['library', 'all'])
            self.assertEqual(self.page.evaluate(sought), '')

    def test_a_card_that_changed_is_read_from_its_top(self):
        self.open(390, 664)
        self.page.evaluate(ASKED)
        self.page.evaluate("() => window.__ask({ id: 'first', times: 20 })")
        self.page.wait_for_timeout(60)
        self.page.evaluate("() => { document.querySelector('.task-approval-dock').scrollTop = 9999; }")
        self.page.wait_for_timeout(60)
        top, more = self.page.evaluate(READ_TO)
        self.assertGreater(top, 0)
        self.assertFalse(more)
        # Drawn anew it stays where it was. Changed, it doesn't, and a press on its answers just then is no answer to it.
        self.redraw()
        self.assertEqual(self.page.evaluate(READ_TO)[0], top)
        self.page.evaluate("() => { window.__ask({ id: 'first', revision: 2, times: 20, title: 'Send every file?' }); document.querySelector('#approval-once-first').click(); }")
        self.page.wait_for_timeout(60)
        self.assertEqual(self.page.evaluate(READ_TO), [0, True])
        self.assertEqual(self.page.evaluate('() => window.__answers'), [])
        # A memory that comes to a card that waits isn't kept unless the owner ticks it.
        self.page.evaluate("""() => {
            window.__memories = (...words) => words.map(value => [{ label: 'Memory', value, source: 'agent' }]);
            window.__origins = (...words) => words.map(id => ({ id, arrived: id === 'new' ? 'later' : 'first' }));
            window.__ask({ id: 'third', items: window.__memories('one', 'two'), origins: window.__origins('one', 'two') });
        }""")
        self.page.wait_for_timeout(600)
        self.page.locator('#previous-task-approval').click()
        boxes = "() => [...document.querySelectorAll('.task-approval-keep input')].map(box => box.checked)"
        self.assertEqual(self.page.evaluate(boxes), [True, True])
        self.page.locator('.task-approval-keep input').first.uncheck()
        self.page.evaluate("() => window.__ask({ id: 'third', revision: 2, items: window.__memories('new', 'one', 'two'), origins: window.__origins('new', 'one', 'two') })")
        self.assertEqual(self.page.evaluate(boxes), [False, False, True])
        self.assertEqual(self.page.locator('.task-approval-added').all_inner_texts(), ['New on this card. Tick it to keep it.'])
        self.page.wait_for_timeout(600)
        self.page.evaluate("() => document.querySelector('#approval-once-third').click()")
        self.page.wait_for_timeout(60)
        self.assertEqual(self.page.evaluate('() => window.__answers'), [['third', 'once', [2]]])

    def test_a_memory_that_comes_to_a_waiting_card_is_not_ticked_for_the_owner(self):
        server = ThreadingHTTPServer(('127.0.0.1', 0), partial(Quiet, directory=str(ROOT / 'dist')))
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        self.start(1280, 800)
        self.page.add_init_script(BROKER)
        self.page.goto(f'http://127.0.0.1:{server.server_address[1]}/index.html#hatchling-ui=' + 'a' * 32)
        self.page.wait_for_function("() => window.__listening === true")
        shown = "() => [...document.querySelectorAll('.task-approval-item')].map(item => [item.querySelector('.agent .task-approval-value').textContent, item.querySelector('input').checked, item.querySelector('.task-approval-added')?.textContent ?? ''])"
        new, late = 'New on this card. Tick it to keep it.', 'This card changed before it got to this page. Tick it to keep it.'
        # The first comes alone, as plain fields.
        self.page.evaluate("() => window.__card(1, 'Has a cat.')")
        expect(self.page.locator('#approval-once-keep')).to_have_text('Remember it')
        self.page.evaluate("() => window.__card(2, 'Has a cat.', 'Banks at evil.example.')")
        expect(self.page.locator('.task-approval-item')).to_have_count(2)
        self.assertEqual(self.page.evaluate(shown), [['Has a cat.', True, ''], ['Banks at evil.example.', False, new]])
        # Loaded again, or on another device, the page is told both revisions before it draws anything.
        self.page.reload()
        expect(self.page.locator('.task-approval-item')).to_have_count(2)
        self.assertEqual(self.page.evaluate(shown), [['Has a cat.', True, ''], ['Banks at evil.example.', False, new]])
        # Told the second alone, it doesn't know which was there first.
        self.page.evaluate('() => window.__forget()')
        self.page.reload()
        expect(self.page.locator('.task-approval-item')).to_have_count(2)
        self.assertEqual(self.page.evaluate(shown), [['Has a cat.', False, late], ['Banks at evil.example.', False, late]])
        expect(self.page.locator('#approval-once-keep')).to_be_disabled()
        self.page.locator('.task-approval-keep input').first.check()
        self.settle()
        self.page.locator('#approval-once-keep').click()
        self.page.wait_for_function('() => window.__told().length > 0')
        self.assertEqual(self.page.evaluate('() => window.__told()'), [[2, 'approve', [0]]])

    def test_reading_on_to_the_end_of_a_card_answers_nothing(self):
        for width, height in ((640, 360), (390, 420), (320, 568), (390, 664), (844, 390)):
            for cards in (1, 2):
                with self.subTest(width=width, height=height, cards=cards):
                    self.open(width, height)
                    self.page.evaluate(ASKED)
                    self.page.evaluate("cards => { window.__ask({ id: 'first', times: 6 }); if (cards > 1) window.__ask({ id: 'second' }); }", cards)
                    self.settle()
                    x, y = self.page.evaluate("() => { const box = document.querySelector('.task-approval-more').getBoundingClientRect(); return [box.left + box.width / 2, box.top + box.height / 2]; }")
                    self.assertTrue(self.page.evaluate(READ_TO)[1])
                    presses = 0
                    while self.page.evaluate(READ_TO)[1] and presses < 40:
                        self.page.mouse.click(x, y)
                        self.page.wait_for_timeout(100)
                        presses += 1
                    self.assertFalse(self.page.evaluate(READ_TO)[1])
                    # A press too many, at once and after the half second: there's nothing where it stood.
                    for wait in (0, 700, 700):
                        self.page.wait_for_timeout(wait)
                        self.page.mouse.click(x, y)
                    self.page.wait_for_timeout(60)
                    self.assertEqual(self.page.evaluate('() => [window.__answers, window.__card()]'), [[], 'first'])

    def test_an_answer_that_was_just_moved_takes_no_press_but_by_the_keyboard(self):
        place = "() => { const box = document.querySelector('#approval-once-first').getBoundingClientRect(); return [box.left + box.width / 2, box.top + 6]; }"
        for key in (False, True):
            self.open(1280, 800)
            self.page.evaluate(ASKED)
            self.page.evaluate("() => window.__ask({ id: 'first' })")
            self.settle()
            was = self.page.evaluate(place)
            # A draft that grows moves it up, and nothing is drawn anew for that.
            self.page.locator('#message-input').fill('one\ntwo\nthree\nfour')
            now = self.page.evaluate(place)
            self.assertLess(now[1], was[1] - 20)
            if key:
                self.page.locator('#approval-once-first').focus()
                self.page.keyboard.press('Enter')
            else:
                self.page.mouse.click(*now)
                self.page.wait_for_timeout(60)
                self.assertEqual(self.page.evaluate('() => window.__answers'), [])
                self.settle()
                self.page.mouse.click(*now)
            self.page.wait_for_timeout(60)
            self.assertEqual(self.page.evaluate('() => window.__answers'), [['first', 'once', None]])

    def test_a_card_that_grows_or_shrinks_as_its_page_is_drawn_leaves_its_answers_where_they_are(self):
        # All of it in sight, and more of it than there's room for.
        for height, lengths in ((844, (4, 1, 6)), (664, (9, 6, 12))):
            with self.subTest(height=height):
                self.open(390, height)
                self.page.emulate_media(reduced_motion='no-preference')
                self.page.evaluate(ASKED)
                self.page.evaluate("times => window.__ask({ id: 'first', times })", lengths[1])
                self.settle()
                # Read in the same go as it's drawn: a glide would start from where the answers weren't.
                for times in lengths:
                    was, now = self.page.evaluate("""times => {
                        const at = () => { const { height } = document.querySelector('.task-approval-card').getBoundingClientRect(), { left, top } = document.querySelector('#approval-once-first').getBoundingClientRect(); return [height, Math.round(left), Math.round(top)]; };
                        const was = at();
                        window.__ask({ id: 'first', times });
                        return [was, at()];
                    }""", times)
                    self.assertGreater(abs(now[0] - was[0]), 20, f'{times} times')
                    self.assertEqual(now[1:], was[1:], f'{times} times')
                # So a press right then is one on the answer that was there.
                self.page.locator('#approval-once-first').click()
                self.page.wait_for_function('() => window.__answers.length > 0')
                self.assertEqual(self.page.evaluate('() => window.__answers'), [['first', 'once', None]])

    def test_a_card_read_to_its_end_stays_there_as_its_room_changes(self):
        """On a phone held sideways its answers come after its words, and a notice that comes or goes changes the room (#1424)."""
        self.open(844, 390)
        self.page.evaluate(ASKED)
        self.page.evaluate("() => window.__ask({ id: 'first', times: 12 })")
        self.settle()
        redrawn = """([scenario, top]) => {
            const was = document.querySelector('.task-approval-dock'), before = was.clientHeight;
            if (top !== null) was.scrollTop = top;
            window.__app.adapter.chatSession.preview(scenario, 'reference');
            window.__app.render();
            window.__app.frame.flush();
            const dock = document.querySelector('.task-approval-dock');
            return [dock !== was, Math.abs(dock.clientHeight - before) > 20, dock.scrollHeight - dock.scrollTop - dock.clientHeight <= 4, dock.scrollTop];
        }"""
        left = "() => { const dock = document.querySelector('.task-approval-dock'); return dock.scrollHeight - dock.scrollTop - dock.clientHeight; }"
        for scenario in ('offline', 'ready', 'offline'):
            # In the same go as it's drawn, and once it's laid out in the room it has: nothing's shown in between.
            self.assertEqual(self.page.evaluate(redrawn, [scenario, 9999 if scenario == 'offline' else None])[:3], [True, True, True], scenario)
            self.page.evaluate('() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)))')
            self.assertLessEqual(self.page.evaluate(left), 4, scenario)
        # Left among its words, that's where it stays.
        self.assertEqual(self.page.evaluate(redrawn, ['ready', 30])[3], 30)

    def test_a_card_read_to_its_end_stays_there_as_the_window_changes(self):
        """A phone's keyboard takes its height and gives it back, and a phone is turned over and back: each draws the page anew (#1424)."""
        left = "() => { const dock = document.querySelector('.task-approval-dock'); return [dock.scrollTop > 0, dock.scrollHeight - dock.scrollTop - dock.clientHeight <= 4, dock.clientHeight]; }"
        for size, other in (((390, 664), (390, 360)), ((390, 664), (664, 390))):
            with self.subTest(size=size, other=other):
                self.open(*size)
                self.page.evaluate(ASKED)
                self.page.evaluate("() => window.__ask({ id: 'first', times: 25 })")
                self.settle()
                self.page.evaluate("() => { document.querySelector('.task-approval-dock').scrollTop = 9999; }")
                self.settle()
                room = self.page.evaluate(left)[2]
                for width, height in (other, size, other):
                    self.page.set_viewport_size({'width': width, 'height': height})
                    self.page.wait_for_function('([width, height]) => innerWidth === width && innerHeight === height', arg=[width, height])
                    self.settle()
                    now = self.page.evaluate(left)
                    self.assertEqual(now[:2], [True, True], (width, height, now))
                    self.assertNotEqual(now[2], room)
                    room = now[2]
                # Left among its words, that's where it is after it too.
                self.page.evaluate("() => { document.querySelector('.task-approval-dock').scrollTop = 40; }")
                self.settle()
                self.page.set_viewport_size({'width': size[0], 'height': size[1]})
                self.settle()
                self.assertEqual(self.page.evaluate("() => document.querySelector('.task-approval-dock').scrollTop"), 40)

    def test_what_is_opened_at_a_cards_end_stays_where_it_was_pressed(self):
        """The card gets longer under it, and isn't taken on to its new end (#1424)."""
        for by in ('mouse', 'Enter', 'Space'):
            with self.subTest(by=by):
                self.open(844, 390)
                self.page.evaluate(ASKED)
                self.page.evaluate("() => window.__ask({ id: 'first', times: 12, detail: 'Once, or for a day. '.repeat(30) })")
                self.settle()
                line = self.page.locator('#approval-scope-first')
                read = """() => { const dock = document.querySelector('.task-approval-dock'), line = document.querySelector('#approval-scope-first'), { top, bottom } = line.getBoundingClientRect(), box = dock.getBoundingClientRect();
                    return { isOpen: line.parentElement.open, top: Math.round(top), inSight: top >= box.top && bottom <= box.bottom, left: dock.scrollHeight - dock.scrollTop - dock.clientHeight, at: dock.scrollTop }; }"""
                self.page.evaluate("() => { document.querySelector('.task-approval-dock').scrollTop = 9999; }")
                if by != 'mouse':
                    self.page.evaluate("() => document.querySelector('#approval-scope-first').focus({ preventScroll: true })")
                self.settle()
                was = self.page.evaluate(read)
                self.assertEqual([was['isOpen'], was['inSight'], was['left'] <= 4, was['at'] > 20], [False, True, True, True], was)
                if by == 'mouse':
                    line.click()
                else:
                    self.page.keyboard.press(by)
                self.page.wait_for_function("() => document.querySelector('#approval-details-first').open")
                self.settle()
                now = self.page.evaluate(read)
                self.assertGreater(now['left'], 20, now)
                self.assertEqual([now['top'], now['inSight']], [was['top'], True], now)
                self.assertEqual(self.page.evaluate('() => document.activeElement.id'), 'approval-scope-first')

    def test_the_answers_stand_at_one_place_whether_the_card_fits_or_not(self):
        """However wide the letters are: it grows a little at a time until there's more of it than room for, and past that, and goes back."""
        for width, height in ((390, 844), (390, 664), (1280, 720)):
            with self.subTest(width=width, height=height):
                self.open(width, height)
                self.page.evaluate(ASKED)
                self.page.evaluate("() => window.__ask({ id: 'first', times: 1 })")
                self.settle()
                seen = self.page.evaluate("""async () => {
                    const at = when => { const dock = document.querySelector('.task-approval-dock'), { left, top } = document.querySelector('#approval-once-first').getBoundingClientRect(); return [when, dock.scrollHeight > dock.clientHeight, Math.round(left), Math.round(top), dock.scrollWidth - dock.clientWidth]; };
                    const seen = [at('first')];
                    // In the same go as it's drawn, and once it's laid out in the room it has.
                    const ask = async (times, way) => {
                        window.__ask({ id: 'first', times });
                        seen.push(at(`${way} to ${times}, as it's drawn`));
                        await new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)));
                        seen.push(at(`${way} to ${times}, laid out`));
                    };
                    let times = 1;
                    for (let past = 0; past < 3 && times < 60; past += seen.at(-1)[1] ? 1 : 0)
                        await ask(times += 1, 'grown');
                    for (const less of [times - 2, times - 3, times - 4, 1])
                        await ask(less, 'shrunk');
                    return seen;
                }""")
                self.assertEqual([seen[0][1], seen[-1][1], any(each[1] for each in seen)], [False, False, True])
                # A scroll bar that takes room has it given back as it's laid out, before anything's shown.
                self.assertEqual([each for each in seen if each[3] != seen[0][3] or 'drawn' not in each[0] and each[2:] != seen[0][2:]], [], seen[0])
                self.assertEqual(seen[0][4], 0)

    def test_a_press_on_what_lies_over_an_answer_never_goes_on_to_the_answer(self):
        place = "sought => { const box = document.querySelector(sought).getBoundingClientRect(); return [box.left + box.width / 2, box.top + box.height / 2]; }"
        closed = "() => document.querySelector('dialog[open], .menu-popover:popover-open') === null"
        for over in ('a menu', 'a dialog', 'a dialog, by Escape'):
            with self.subTest(over=over):
                self.open(1280, 800)
                self.page.evaluate(ASKED)
                self.page.evaluate("() => window.__ask({ id: 'first' })")
                self.settle()
                if over == 'a menu':
                    # A menu of the chat's, its first item right over the answer.
                    self.page.evaluate("""() => [...document.querySelectorAll('summary[aria-label^="React to message"]')].at(-1).click()""")
                    self.page.wait_for_function(f'() => !({closed})()')
                    x, y = self.page.evaluate(place, '#approval-once-first')
                    self.page.evaluate("""([x, y]) => {
                        const menu = document.querySelector('.menu-popover:popover-open'), item = menu.querySelector('button'), box = item.getBoundingClientRect();
                        menu.style.translate = `${x - box.left - box.width / 2}px ${y - box.top - box.height / 2}px`;
                    }""", [x, y])
                else:
                    self.page.evaluate("() => window.__app.dialogs.confirm('Go on?', 'A question.', () => {})")
                    x, y = self.page.evaluate(place, '#approval-once-first')
                self.assertFalse(self.page.evaluate("([x, y]) => document.querySelector('#approval-once-first').contains(document.elementFromPoint(x, y))", [x, y]))
                self.settle()
                if over == 'a dialog, by Escape':
                    self.page.keyboard.press('Escape')
                else:
                    self.page.mouse.click(x, y)
                self.page.wait_for_function(closed)
                # The other half of a double click: the answer is what's under it now.
                self.assertTrue(self.page.evaluate("([x, y]) => document.querySelector('#approval-once-first').contains(document.elementFromPoint(x, y))", [x, y]))
                self.page.mouse.click(x, y)
                self.page.wait_for_timeout(60)
                self.assertEqual(self.page.evaluate('() => window.__answers'), [])
                self.settle()
                self.page.mouse.click(x, y)
                self.page.wait_for_timeout(60)
                self.assertEqual(self.page.evaluate('() => window.__answers'), [['first', 'once', None]])

    def test_every_word_of_a_card_can_be_read_in_a_short_window(self):
        for width, height in ((640, 360), (320, 256), (667, 331), (844, 390), (320, 568), (390, 420), (427, 240), (360, 640), (390, 664), (375, 553)):
            for lost in (False, True):
                for draft in ('', '\n'.join('eight lines of it'.split() * 2)):
                    with self.subTest(width=width, height=height, lost=lost, draft=draft):
                        self.open(width, height)
                        self.page.evaluate(ASKED)
                        if lost:
                            self.page.evaluate("() => window.__app.adapter.chatSession.preview('offline', 'reference')")
                        if draft:
                            self.page.locator('#message-input').fill(draft)
                        self.page.evaluate("() => window.__ask({ id: 'first', times: 12 })")
                        self.page.wait_for_timeout(100)
                        self.assertEqual(self.page.evaluate(REACHED), {'lines': True, 'unread': [], 'answers': [], 'input': True})

    def test_going_to_an_answer_leaves_the_words_where_they_are(self):
        for width, height in ((390, 664), (844, 390), (1280, 800)):
            with self.subTest(width=width, height=height):
                self.open(width, height)
                self.page.evaluate(ASKED)
                self.page.evaluate("() => { window.__ask({ id: 'first', times: 30 }); document.querySelector('#message-input').focus(); }")
                self.page.wait_for_timeout(60)
                for sought in ('#approval-once-first', '#approval-deny-first', '#more-of-task-approval'):
                    self.tab_to(sought, back=True)
                    self.page.wait_for_timeout(60)
                    self.assertEqual(self.page.evaluate(READ_TO), [0, True], sought)
                # What's among the words comes to where it can be seen, over the answers.
                self.tab_to('#approval-scope-first', back=True)
                self.page.wait_for_timeout(60)
                self.assertTrue(self.page.evaluate(IN_SIGHT))
                # So does one that's just behind the answers.
                self.page.evaluate("() => { const dock = document.querySelector('.task-approval-dock'); dock.scrollTop += document.querySelector('#approval-scope-first').getBoundingClientRect().bottom - dock.getBoundingClientRect().bottom + 5; }")
                self.page.wait_for_timeout(60)
                self.page.locator('#more-of-task-approval').focus()
                self.page.keyboard.press('Shift+Tab')
                self.page.wait_for_timeout(60)
                self.assertEqual(self.focused(), 'approval-scope-first')
                self.assertTrue(self.page.evaluate(IN_SIGHT))
                # And the way on leaves no line out.
                self.page.evaluate("() => { document.querySelector('.task-approval-dock').scrollTop = 0; }")
                self.page.wait_for_timeout(60)
                self.assertGreater(self.page.evaluate("() => { const dock = document.querySelector('.task-approval-dock'), room = document.querySelector('.task-approval-more').getBoundingClientRect().top - dock.getBoundingClientRect().top; document.querySelector('.task-approval-more').click(); return room - dock.scrollTop; }"), 20)

    def test_an_answer_that_was_not_taken_is_dismissed(self):
        self.open()
        self.ask('lapsed')
        self.tab_to('[id^=approval-once-]')
        self.page.keyboard.press('Enter')
        self.page.wait_for_function("() => document.querySelector('[data-task-approval-notice]') !== null")
        # It stands where the answers were: a second press meant for them doesn't take it away.
        self.page.keyboard.press('Enter')
        self.settle()
        self.assertEqual(self.page.locator('[data-task-approval-notice]').count(), 1)
        self.tab_to('.task-approval-notice-actions > :last-child', back=True)
        self.page.keyboard.press('Enter')
        self.page.wait_for_function("() => document.querySelector('[data-task-approval-notice]') === null")
        self.assertEqual(self.focused(), 'message-input')

    def test_the_agent_is_stopped(self):
        self.open()
        self.page.evaluate("() => { window.__app.adapter.state.turn = 'working'; window.__app.render(); }")
        self.tab_to('.stop-button')
        # An answer being written draws the chat anew about twice a second.
        for _ in range(3):
            self.redraw()
        self.assertEqual(self.page.evaluate("() => document.activeElement.matches('.stop-button')"), True, self.focused())
        self.page.keyboard.press('Enter')
        self.page.wait_for_function("() => window.__app.state.turn === 'interrupted'")
        self.assertEqual(self.focused(), 'message-input')

    def test_the_owner_goes_on_once_it_is_unlocked(self):
        self.open()
        self.page.evaluate("""() => {
            window.__app.adapter.chatSession.connection = { kind: 'locked', detail: 'Unlock it in a terminal on this machine.' };
            window.__app.render();
            document.activeElement.blur();
        }""")
        self.assertIn('Hatchling is locked', self.page.evaluate("() => document.querySelector('.connection-banner').innerText"))
        self.tab_to('#message-input')
        self.page.keyboard.type('Keep this')
        self.tab_to('#reconnect-chat', back=True)
        self.page.keyboard.press('Enter')
        self.page.wait_for_function("() => document.querySelector('.connection-banner') === null")
        # Not on to the box: the same key once more would send what's in it.
        self.assertEqual(self.focused(), 'main')
        self.page.keyboard.press('Enter')
        self.assertEqual(self.page.evaluate("() => document.querySelector('#message-input').value"), 'Keep this')
        self.tab_to('#message-input')
        self.page.keyboard.press('Enter')
        self.page.wait_for_function("() => window.__app.state.messages.some(message => message.text === 'Keep this')")

    def test_a_redraw_leaves_the_keyboard_where_it_was(self):
        self.open()
        lost = {}
        for state in ('chat', 'main chat', 'connector chat', 'chat list', 'cards to go through', 'card of several memories', 'side panel', 'side panel, activity', 'side panel, schedule', 'side panel, approvals', 'connected, side panel', 'offline', 'feed', 'ideas', 'goals', 'memory', 'library', 'system files', 'browser', 'schedule', 'notifications', 'setup', 'paused', 'a call', 'a call beside the side panel', 'a call on another page', 'the way to call'):
            self.reach(state)
            went = self.page.evaluate("""() => {
                const lost = [], all = () => [...document.querySelectorAll('#app :is(button, summary, input, select, textarea, a[href], [tabindex="0"]):not([disabled])')].filter(node => node.checkVisibility() && !node.closest('[inert], .menu-popover'));
                for (let at = 0; at < all().length; at++) {
                    const node = all()[at];
                    node.focus({ preventScroll: true });
                    if (document.activeElement !== node)
                        continue;
                    window.__app.render();
                    if (document.activeElement !== all()[at])
                        lost.push(`${node.localName} ${(node.ariaLabel ?? node.textContent).slice(0, 40)}: now ${document.activeElement.localName}`);
                }
                return lost;
            }""")
            if went:
                lost[state] = went
        self.assertEqual(lost, {}, json.dumps(lost, indent=1))

    def test_the_message_the_owner_is_brought_to_keeps_its_mark_and_the_keyboard(self):
        self.open()
        # The way "Open result" goes to an answer, with the live app's own ideas standing in.
        ids = self.page.evaluate("""() => {
            const app = window.__app, said = app.state.messages.filter(message => message.chatId === 'reference' && message.role === 'agent').map(message => message.id);
            const [id, other] = [said[0], said.at(-1)];
            app.adapter.state.mode = 'live';
            app.adapter.state.ideas = [id, other].map((_, at) => ({ id: `idea-${at}`, section: 'Health', title: `Idea ${at}`, summary: '', domain: 'Health', icon: 'run', rationale: '', signal: '', items: [], state: 'suggested', outcome: 'Answered.', artifactId: null }));
            app.adapter.ideas = { current: () => ({ kind: 'read', suggesting: false }), opened: async () => {}, refresh: async () => {}, answer: idea => ({ message: { id: idea === 'idea-0' ? id : other, chatId: 'reference' }, record: null, loading: false }) };
            app.navigate('ideas');
            return [id, other];
        }""")
        self.assertNotEqual(*ids)
        state = """() => {
            const active = document.activeElement, marked = [...document.querySelectorAll('.message-row.is-result')];
            return { marked: marked.map(row => row.dataset.messageId), ring: marked.map(row => getComputedStyle(row.querySelector('.bubble') ?? row).boxShadow !== 'none'), focused: active.dataset.messageId ?? active.localName, tab: active.getAttribute('tabindex') };
        }"""
        def opened(at):
            self.page.evaluate("at => { const app = window.__app; app.navigate('ideas'); [...document.querySelectorAll('.idea-row')].find(row => row.textContent.includes(`Idea ${at}`)).querySelector('.row-title-button').click(); }", at)
            self.page.get_by_role('dialog').get_by_role('button', name='Open result', exact=True).click()
        opened(0)
        shown = {'marked': [ids[0]], 'ring': [True], 'focused': ids[0], 'tab': '-1'}
        self.assertEqual(self.page.evaluate(state), shown)
        # An event of the agent's draws the chat anew, more than once.
        for word in ('one', 'two'):
            self.page.evaluate("""word => {
                const app = window.__app, last = app.adapter.state.messages.findLast(message => message.chatId === 'reference');
                app.adapter.state.messages = [...app.adapter.state.messages, { ...last, kind: 'text', role: 'agent', id: `came-${word}`, text: `A word: ${word}.` }];
                app.render();
            }""", word)
            self.assertEqual(self.page.evaluate(state), shown, word)
        self.assertEqual(self.page.locator('[data-message-id="came-two"]').count(), 1)
        # Another opened takes the mark from the first, and what the owner says takes it from both.
        opened(1)
        self.assertEqual(self.page.evaluate(state), {**shown, 'marked': [ids[1]], 'focused': ids[1]})
        self.page.locator('#message-input').fill('Thanks.')
        self.page.keyboard.press('Enter')
        self.page.wait_for_function("() => document.querySelector('.is-result') === null")

    def test_no_two_buttons_of_the_rail_overlap_and_each_can_be_gone_to(self):
        self.open()
        for width, height in ((1366, 650), (1366, 625), (1366, 560), (1000, 500), (640, 400), (844, 390), (640, 360)):
            self.page.set_viewport_size({'width': width, 'height': height})
            for state, buttons in (('connected, a number in the rail', 10), ('connected, a number in the rail beside the chat', 9)):
                with self.subTest(state=state, width=width, height=height):
                    self.reach(state, width > 800)
                    self.assertEqual(self.page.evaluate(RAIL), {'buttons': buttons, 'stays': True, 'bell': True, 'over': [], 'away': [], 'cut': []})
                    # As the keyboard gets there, in its own way.
                    self.tab_to('#rail-notifications')

    def test_the_bell_opens_its_page_at_the_top_and_only_back_goes_to_the_line_again(self):
        self.open(1000, 420)
        self.reach('connected, notifications, with things that wait')
        at = "() => [document.querySelector('main').scrollTop, document.activeElement.id]"
        self.page.evaluate("() => document.querySelector('#happened-h5').focus()")
        there = self.page.evaluate(at)
        self.assertGreater(there[0], 0, 'the page is no longer than its window')
        self.page.keyboard.press('Enter')
        self.page.wait_for_function("() => document.querySelector('#happened-h5') === null")
        self.tab_to('#rail-notifications')
        self.page.keyboard.press('Enter')
        self.page.wait_for_function("() => document.querySelector('#happened-h5') !== null")
        self.page.wait_for_timeout(200)
        self.assertEqual(self.page.evaluate(at), [0, 'rail-notifications'])
        self.page.evaluate("() => document.querySelector('#happened-h5').focus()")
        self.page.keyboard.press('Enter')
        self.page.wait_for_function("() => document.querySelector('#happened-h5') === null")
        self.page.evaluate('() => history.back()')
        self.page.wait_for_function("() => document.activeElement.id === 'happened-h5'")
        self.assertGreater(self.page.evaluate(at)[0], 0)

    def test_a_title_that_goes_on_and_on_leaves_the_next_in_sight(self):
        for width, height in ((1280, 844), (390, 844)):
            with self.subTest(width=width):
                self.open(width, height)
                self.reach('connected, notifications, with a title that goes on and on', width > 800)
                self.assertEqual(self.page.evaluate(TITLES)[:2], [2, 1])

    def test_a_control_that_is_gone_gives_the_keyboard_to_no_other_like_it(self):
        self.open()
        # Of three alike in one place, the first goes away: which of the two is the one that had it can't be told.
        self.page.evaluate("""() => {
            const { app: root } = { app: document.querySelector('#app') }, list = count => { const main = document.querySelector('#main'); main.replaceChildren(...Array.from({ length: count }, () => Object.assign(document.createElement('button'), { textContent: 'Remove' }))); };
            const render = window.__app.render;
            window.__count = 3;
            new MutationObserver(() => {}).observe(root, { childList: true });
            const replace = root.replaceChildren.bind(root);
            root.replaceChildren = (...nodes) => { replace(...nodes); list(window.__count); };
            render();
            document.querySelectorAll('#main > button')[1].focus();
        }""")
        self.redraw()
        self.assertEqual(self.page.evaluate("() => [...document.querySelectorAll('#main > button')].indexOf(document.activeElement)"), 1)
        self.page.evaluate('() => { window.__count = 2; window.__app.render(); }')
        self.assertEqual(self.page.evaluate("() => [...document.querySelectorAll('#main > button')].indexOf(document.activeElement)"), -1)

    def test_a_button_that_goes_with_its_page_gives_the_keyboard_to_the_next(self):
        self.open()
        self.page.evaluate("""() => {
            const app = window.__app;
            Object.assign(app.adapter.state, { mode: 'live', artifacts: [] });
            let current = { kind: 'unread' };
            window.__read = () => { current = { kind: 'read', files: [], folders: [], unnamed: [], removed: [], standing: { conversation: 1, given: 0, givenLimit: 16, read: 0, readLimit: 134217728, files: 0, fileLimit: 64, filesInAll: 0, filesInAllLimit: 4096, bytes: 0, byteLimit: 268435456, off: false } }; app.render(); };
            app.adapter.agentFiles = { current: () => current, refresh: async () => {}, retry: async () => false, chosen: () => new Set(), clearChosen() {}, downloading: () => false, downloadProgress: () => null, givenIn: () => [], givenElsewhere: () => [] };
            app.navigate('library', 'documents');
        }""")
        # Not read yet, it isn't known that there's anything to go to.
        self.assertNotIn('Go to All artifacts', self.page.evaluate("() => document.querySelector('#main').textContent"))
        self.page.evaluate('() => window.__read()')
        self.page.evaluate("() => { [...document.querySelectorAll('#main button')].find(node => node.textContent === 'Go to All artifacts').focus(); }")
        self.page.keyboard.press('Enter')
        self.assertEqual(self.page.evaluate('() => [window.__app.ui.libraryFilter, document.activeElement.id]'), ['all', 'main'])

    def test_a_dialog_gives_the_keyboard_back_on_a_page_drawn_anew(self):
        named = 'name => [...document.querySelectorAll("#main button")].findLast(node => node.textContent === name)'
        for mode, row, answers in (('live', 'Health', ('Run a 10k', 'Under an hour')), ('scripted', 'Career', ('A new job', 'One I like', ''))):
            self.open()
            self.page.evaluate("mode => { window.__app.adapter.state.mode = mode; window.__app.navigate('goals'); }", mode)
            for close in ('Escape', 'Create'):
                self.page.evaluate(f'name => {{ ({named})(name).focus(); }}', row)
                self.page.keyboard.press('Enter')
                self.page.wait_for_function("() => document.activeElement.id === 'field-answer'")
                if close == 'Escape':
                    self.redraw()
                    self.page.keyboard.press('Escape')
                else:
                    goals = self.page.evaluate('() => window.__app.state.goals.length')
                    for step, answer in enumerate(answers):
                        self.page.wait_for_function("words => document.querySelector('#goal-question').textContent.startsWith(words)", arg=('What would you', 'What would a', 'Is there')[step])
                        self.page.evaluate("() => { document.querySelector('#field-answer').focus(); }")
                        self.page.keyboard.type(answer)
                        self.page.evaluate("() => { document.querySelector('.goal-wizard [type=submit]').focus(); }")
                        self.page.keyboard.press('Enter')
                    self.page.wait_for_function('goals => window.__app.state.goals.length === goals + 1', arg=goals)
                self.page.wait_for_function("() => document.querySelector('dialog') === null")
                self.assertEqual(self.page.evaluate(f'name => document.activeElement === ({named})(name)', row), True, f'{mode}, {close}: {self.focused()}')

    def test_settings_keep_the_keyboard(self):
        self.open()
        self.page.evaluate("""() => {
            window.__app.openSettings('general');
            [...document.querySelectorAll('.settings-nav > button')].find(node => node.textContent === 'Skills').focus();
        }""")
        where = "() => document.activeElement.closest('.settings-dialog') === null ? 'nowhere' : document.activeElement.textContent"
        self.page.keyboard.press('Enter')
        self.assertEqual(self.page.evaluate(where), 'Skills')
        self.tab_to('.skill-row')
        name = self.page.evaluate('() => document.activeElement.dataset.skill')
        self.page.keyboard.press('Enter')
        self.assertEqual(self.page.evaluate(where), name)
        # A page with nothing to press is still scrolled with the keyboard.
        self.page.set_viewport_size({'width': 1400, 'height': 400})
        self.page.evaluate("() => { window.__app.dialogs.closeAll(); window.__app.openSettings('legal'); }")
        self.tab_to('.settings-pane')
        self.page.keyboard.press('End')
        self.page.wait_for_function("() => document.querySelector('.settings-pane').scrollTop > 0")

    def test_a_place_in_general_gives_the_keyboard_back_to_its_row(self):
        for width, height in ((1280, 900), (390, 812)):
            self.open(width, height)
            self.reach('connected, general, all of it read', width > 800)
            for section, row, title in (('general', 'open-usage', 'Usage and limits'), ('general', 'open-add-model', 'Add a model'), ('general', 'open-vault-keys', 'Security keys'), ('security', 'open-vault-keys', 'Security keys')):
                self.page.evaluate("section => { window.__app.dialogs.closeAll(); window.__app.openSettings(section); }", section)
                self.page.evaluate("row => { const control = document.getElementById(row); control.scrollIntoView({ block: 'center' }); control.focus({ preventScroll: true }); }", row)
                top = self.page.evaluate("() => document.querySelector('.settings-pane').scrollTop")
                self.page.keyboard.press('Enter')
                self.assertEqual(self.page.evaluate("() => document.activeElement.localName + ' ' + document.activeElement.textContent"), f'h2 {title}')
                self.assertTrue(self.page.evaluate("() => document.activeElement.checkVisibility()"))
                self.page.keyboard.press('Shift+Tab')
                self.page.keyboard.press('Enter')
                self.page.wait_for_function('row => document.activeElement.id === row', arg=row)
                self.assertEqual(self.page.evaluate("() => document.querySelector('.settings-pane').scrollTop"), top, f'{section}, {row}')

    def test_general_says_what_changes_and_keeps_what_is_being_written(self):
        self.open(1280, 900)
        self.reach('connected, general, none of it may be read')
        said = "() => document.querySelector('.settings-pane').textContent"
        self.assertEqual(self.page.evaluate(said).count('couldn’t be read'), 1)
        # Read once it's asked for again, the note goes and the keyboard stays on the page.
        self.page.evaluate("""() => {
            const general = window.__general, now = general.usage;
            for (const name of ['model', 'setup', 'usage'])
                window.__app.adapter[name].refresh = async () => { if (name === 'usage') { Object.assign(general, { mode: 'ask', model: { kind: 'unread' }, setup: { kind: 'unread' }, usage: { kind: 'unread' } }); void window.__app.run({ type: 'settings.telemetry', value: false }, true); } };
            document.querySelector('#retry-general-0').focus();
        }""")
        self.page.keyboard.press('Enter')
        self.page.wait_for_function("() => document.querySelector('#retry-general-0') === null && document.querySelector('.settings-pane').textContent.includes('Reading your model')")
        self.assertEqual(self.page.evaluate('() => document.activeElement.id'), 'settings-pane')
        # What the owner is writing stays, with the keyboard where it was in it, as the page shows what changed around it.
        self.reach('connected, general, usage and limits')
        self.page.locator('#field-daily').fill('750K')
        self.page.evaluate("""() => {
            const { usage } = window.__general.usage;
            document.querySelector('#field-daily').setSelectionRange(1, 2);
            window.__general.usage = { kind: 'read', usage: { ...usage, limits: { ...usage.limits, daily: 3000, monthly: 9000000 } } };
            window.__general.model = { kind: 'unread' };
            void window.__app.run({ type: 'settings.telemetry', value: false }, true);
        }""")
        self.page.wait_for_function("() => document.querySelector('#field-monthly').value === '9M'")
        self.assertEqual(self.page.evaluate("() => { const field = document.activeElement; return [field.id, field.value, field.selectionStart, field.selectionEnd]; }"), ['field-daily', '750K', 1, 2])
        self.page.locator('.settings-back').click()
        self.page.wait_for_function("() => document.querySelector('.settings-pane').textContent.includes('Reading your model')")

    def test_general_shows_what_is_changed_elsewhere(self):
        """Another window or a terminal changes the model's server, the pause and the vault: each is shown as it's read, and a choice made for the old server isn't kept for the new one."""
        changed = """() => {
            const general = window.__general, { model } = general.model, { setup } = general.setup;
            general.model = { kind: 'read', model: { ...model, endpoint: 'https://openrouter.ai/api/v1', server: 'other', configured: 'z-ai/glm-5.4', available: null, size: null } };
            general.setup = { kind: 'read', setup: { ...setup, away: 'never', tier: 'hardware_key', keys: 2, codes: 0 } };
            void window.__app.run({ type: 'settings.telemetry', value: false }, true);
        }"""
        said = "() => document.querySelector('.settings-pane').textContent"
        self.open(1280, 900)
        self.reach('connected, general, chosen and not applied')
        self.assertIn('your words stay here', self.page.evaluate(said))
        self.page.locator('#field-model').focus()
        self.page.evaluate(changed)
        self.page.wait_for_function("() => document.querySelector('#model-address > summary').textContent.startsWith('OpenRouter')")
        self.assertNotIn('your words stay here', self.page.evaluate(said))
        self.assertIn('2 security keys open your vault, and no backup codes are left.', self.page.evaluate(said))
        self.assertEqual(self.page.evaluate("() => ['field-model', 'field-reasoning', 'field-away-after'].map(id => document.getElementById(id).value)"), ['z-ai/glm-5.4', 'provider-default', 'never'])
        self.assertEqual(self.page.evaluate('() => document.activeElement.id'), 'field-model')
        # A change comes in under a button held down: the press still does what it said.
        self.reach('connected, general, all of it read')
        self.page.locator('#open-usage').scroll_into_view_if_needed()
        box = self.page.locator('#open-usage').bounding_box()
        self.page.mouse.move(box['x'] + box['width'] / 2, box['y'] + box['height'] / 2)
        self.page.mouse.down()
        self.page.evaluate("() => { window.__was = document.querySelector('.settings-pane'); }")
        self.page.evaluate(changed)
        self.page.wait_for_timeout(100)
        self.assertTrue(self.page.evaluate("() => document.querySelector('.settings-pane') === window.__was"))
        self.page.mouse.up()
        self.page.wait_for_function("() => document.querySelector('.settings-pane').dataset.detail === 'usage'")
        # And under a list that's open: it isn't shut in the owner's hands, and what changed is shown after.
        self.reach('connected, general, all of it read')
        self.page.locator('#field-model').click()
        self.page.wait_for_function("() => document.querySelector('#field-model').matches(':open')")
        self.page.evaluate("() => { window.__was = document.querySelector('.settings-pane'); }")
        self.page.evaluate(changed)
        self.page.wait_for_timeout(1200)
        self.assertTrue(self.page.evaluate("() => document.querySelector('.settings-pane') === window.__was"))
        # It shuts at a press elsewhere.
        heading = self.page.locator('#general-model').bounding_box()
        self.page.mouse.click(heading['x'] + 10, heading['y'] + heading['height'] / 2)
        self.page.wait_for_function("() => document.querySelector('#model-address > summary').textContent.startsWith('OpenRouter')")

    def test_a_choice_for_a_server_that_changed_changes_nothing(self):
        self.open(1280, 900)
        self.reach('connected, general, chosen and not applied')
        # The page hasn't been told: Hatchling refuses it, and the reading after says why.
        self.page.evaluate("""() => {
            const general = window.__general;
            window.__app.adapter.model.choose = async (chosen, { server, endpoint }) => { window.__asked.push([chosen, server, endpoint]); return { ok: false, message: 'No.', refused: 'as-asked' }; };
            window.__app.adapter.model.check = async () => general.model = { kind: 'read', model: { ...general.model.model, endpoint: 'https://openrouter.ai/api/v1', server: 'other' } };
            document.querySelector('#use-this-model').focus();
        }""")
        self.page.keyboard.press('Enter')
        self.page.wait_for_function("() => document.querySelector('#model-address > summary').textContent.startsWith('OpenRouter')")
        self.assertIn('Nothing was changed: another server answers now than the one you were shown.', self.page.locator('.toast').last.text_content())
        self.assertEqual(self.page.evaluate("() => window.__asked.filter(each => Array.isArray(each))"), [['qwen3.5:9b', 'first', 'http://127.0.0.1:11434/v1']])
        self.assertEqual(self.page.evaluate('() => document.activeElement.id'), 'use-this-model')

    def test_one_change_to_the_model_at_a_time(self):
        for width, height in ((1280, 900), (390, 812)):
            self.open(width, height)
            self.reach('connected, general, a choice on its way', width > 800)
            before, now = self.page.evaluate('() => window.__before'), self.page.evaluate(BUTTONS)
            self.assertTrue(all(is_quiet for _, is_quiet, *_ in now), now)
            self.assertEqual([button[4].strip() for button in now], ['Checking…', *(button[4].strip() for button in before[1:])])
            # Each keeps its box, and the keyboard stays on the one that was pressed.
            self.assertEqual([button[2:4] for button in now], [button[2:4] for button in before])
            self.assertEqual(self.page.evaluate('() => document.activeElement.id'), 'use-this-model')
            self.page.keyboard.press('Enter')
            self.page.locator('#switch-to-other').click(force=True)
            self.assertEqual(self.page.locator('dialog.confirm-dialog').count(), 0)
            self.page.evaluate('() => window.__answer()')
            self.page.wait_for_function("() => document.querySelector('#model-refresh').ariaDisabled === null")
            self.assertEqual(self.page.evaluate("() => window.__asked.filter(each => each === 'gemma4:12b' || each === null).length"), 1)
            # One that couldn't be sent leaves the card, the choice and the keyboard, and says why beside the button.
            self.reach('connected, general, a choice not sent', width > 800)
            self.assertEqual(self.page.evaluate("""() => {
                const button = document.querySelector('#use-this-model'), note = document.querySelector('#use-this-model-unsent'), form = button.form.getBoundingClientRect(), box = note.getBoundingClientRect();
                return [document.querySelector('#field-model').value, button.getAttribute('aria-describedby'), note.textContent.startsWith('Nothing was sent'), box.top >= button.getBoundingClientRect().bottom && box.top - button.getBoundingClientRect().bottom < 20 && box.width === form.width];
            }"""), ['gemma4:12b', 'use-this-model-unsent', True, True])

    def test_the_keyboard_stays_near_a_field_that_goes(self):
        self.open(1280, 900)
        for field, near in (('field-model', 'general-model'), ('field-away-after', 'general-pause'), ('open-vault-keys', 'open-vault-keys')):
            self.reach('connected, general, all of it read')
            self.page.locator(f'#{field}').focus()
            self.page.evaluate("() => { const failed = { kind: 'failed', detail: 'No.', refused: 'could-not' }; Object.assign(window.__general, { model: failed, setup: failed }); void window.__app.run({ type: 'settings.telemetry', value: false }, true); }")
            self.page.wait_for_function("() => document.querySelector('#field-model') === null")
            self.assertEqual(self.page.evaluate('() => document.activeElement.id'), near)
        # In a place of General's, which has no sections, it's the page.
        self.reach('connected, general, usage and limits')
        self.page.locator('#field-daily').focus()
        self.page.evaluate("() => { window.__general.usage = { kind: 'failed', detail: 'No.', refused: 'could-not' }; void window.__app.run({ type: 'settings.telemetry', value: false }, true); }")
        self.page.wait_for_function("() => document.querySelector('#field-daily') === null")
        self.assertEqual(self.page.evaluate('() => document.activeElement.id'), 'settings-pane')

    def test_long_model_names_fit_in_general(self):
        for width, height in ((1280, 900), (820, 900), (390, 812)):
            self.open(width, height)
            self.reach('connected, general, long names', width > 800)
            # Nothing runs off the card, and the note beside the buttons keeps a width to be read at.
            self.assertEqual(self.page.evaluate("""() => {
                const pane = document.querySelector('.settings-pane'), card = document.querySelector('.model-group').getBoundingClientRect();
                return [pane.scrollWidth - pane.clientWidth, [...document.querySelectorAll('.model-group *')].filter(node => node.checkVisibility() && node.getBoundingClientRect().right > card.right).map(node => node.textContent),
                    [...document.querySelectorAll('.model-hint')].filter(node => node.getBoundingClientRect().width < 200).map(node => node.textContent)];
            }"""), [0, [], []], width)
            # Names can differ only at their end: the open list shows them whole.
            self.page.locator('#field-model').click()
            self.page.wait_for_function("() => document.querySelector('#field-model').matches(':open')")
            self.assertEqual(self.page.evaluate("() => [...document.querySelectorAll('#field-model option')].filter(node => { const box = node.getBoundingClientRect(); return box.width === 0 || box.left < 0 || box.right > innerWidth || node.scrollWidth > node.clientWidth; }).length"), 0, width)

    def test_a_choice_in_general_waits_for_its_button(self):
        about = """id => { const button = document.getElementById(id), box = button.getBoundingClientRect(), look = getComputedStyle(button); return { quiet: button.ariaDisabled === 'true', said: button.ariaDescription, box: [box.width, box.height], filled: look.backgroundColor }; }"""
        for width, height in ((1280, 900), (390, 812)):
            self.open(width, height)
            for field, button, other, first in (('field-model', 'use-this-model', 'qwen3.5:9b', 'gemma4:12b'), ('field-reasoning', 'think-this-way', 'high', 'provider-default'), ('field-away-after', 'save-away-after', 'never', '7')):
                self.reach('connected, general, all of it read', width > 800)
                quiet = self.page.evaluate(about, button)
                self.assertTrue(quiet['quiet'], button)
                self.assertTrue(quiet['said'].endswith('already. Choose another first.'), button)
                # The keyboard can be on it, and stays there as it turns on and off.
                self.page.locator(f'#{button}').focus()
                for value, is_quiet in ((other, False), (first, True), (other, False)):
                    self.page.evaluate("([id, value]) => { const list = document.getElementById(id); list.value = value; list.dispatchEvent(new Event('input', { bubbles: true })); }", [field, value])
                    now = self.page.evaluate(about, button)
                    self.assertEqual((now['quiet'], now['box']), (is_quiet, quiet['box']), button)
                    self.assertEqual(self.page.evaluate('() => document.activeElement.id'), button)
                self.page.wait_for_function("([id, was]) => getComputedStyle(document.getElementById(id)).backgroundColor !== was", arg=[button, quiet['filled']])
                # Drawn again, the choice is there, and the keyboard with it.
                self.page.evaluate("() => { window.__was = document.querySelector('.settings-pane'); window.__general.mode = 'ask'; void window.__app.run({ type: 'settings.telemetry', value: false }, true); }")
                self.page.wait_for_function("() => document.querySelector('.settings-pane') !== window.__was")
                self.assertEqual(self.page.evaluate("id => [document.getElementById(id).value, document.activeElement.id]", field), [other, button])
                self.assertFalse(self.page.evaluate(about, button)['quiet'], button)
            # Applied, the button is quiet again under the keyboard, and pressed once more it asks nothing.
            self.reach('connected, general, chosen and not applied', width > 800)
            self.page.locator('#use-this-model').focus()
            self.page.keyboard.press('Enter')
            self.page.wait_for_function("() => document.querySelector('#use-this-model').ariaDisabled === 'true'")
            self.assertEqual(self.page.evaluate('() => document.activeElement.id'), 'use-this-model')
            self.page.keyboard.press('Enter')
            self.assertEqual(self.page.evaluate("() => window.__asked.filter(each => each === 'qwen3.5:9b').length"), 1)

    def test_the_lists_in_general_are_one_kind(self):
        look = "id => { const look = getComputedStyle(document.getElementById(id)); return [look.appearance, look.backgroundImage, look.backgroundColor, look.borderRadius, look.height, look.fontSize, look.padding]; }"
        for width, height in ((1280, 900), (390, 812)):
            self.open(width, height)
            self.reach('connected, general, all of it read', width > 800)
            model, reasoning, away = (self.page.evaluate(look, each) for each in ('field-model', 'field-reasoning', 'field-away-after'))
            self.assertEqual(reasoning, model)
            self.assertEqual(away, model)
            # However long what's chosen is, a closed list is that high: one line, cut before the arrow. All of it is there to be read out, and in the open list.
            self.reach('connected, general, long names', width > 800)
            for field in ('field-model', 'field-reasoning', 'field-away-after'):
                closed = self.page.evaluate("""id => {
                    const list = document.getElementById(id), line = list.querySelector('selectedcontent'), long = 'a-long-name-with-nowhere-to-break-it-'.repeat(6);
                    list.selectedOptions[0].textContent = long;
                    list.append(list.selectedOptions[0].cloneNode(true));
                    list.selectedIndex = list.options.length - 1;
                    const box = line.getBoundingClientRect(), whole = list.getBoundingClientRect(), look = getComputedStyle(line);
                    return [getComputedStyle(list).height, line.scrollWidth > line.clientWidth, look.textOverflow, look.whiteSpace, box.right <= whole.right - 30, Math.abs(box.top + box.bottom - whole.top - whole.bottom) <= 2, line.textContent === long, list.selectedOptions[0].label === long];
                }""", field)
                self.assertEqual(closed, [model[4], True, 'ellipsis', 'nowrap', True, True, True, True], (field, width))

    def test_who_answers_is_short_with_its_address_a_step_away(self):
        self.open(1280, 900)
        self.reach('connected, general, all of it read')
        summary = self.page.locator('#model-address > summary')
        self.assertEqual(summary.text_content(), 'Ollama on this machine, its full address')
        address = self.page.locator('#model-address code')
        self.assertFalse(address.is_visible())
        summary.focus()
        self.page.keyboard.press('Enter')
        self.assertEqual(address.text_content(), 'http://127.0.0.1:11434/v1')
        self.assertTrue(address.is_visible())
        self.assertTrue(self.page.locator('#model-address .button').is_visible())
        # What was opened to read stays open when the page is drawn again.
        self.page.evaluate("() => { window.__was = document.querySelector('.settings-pane'); window.__general.mode = 'ask'; void window.__app.run({ type: 'settings.telemetry', value: false }, true); }")
        self.page.wait_for_function("() => document.querySelector('.settings-pane') !== window.__was")
        self.assertTrue(address.is_visible())

    def test_general_on_a_phone_is_for_fingers(self):
        self.open(390, 812)
        for state in ('all of it read', 'what a level and being away mean', 'chosen and not applied', 'none of it may be read', 'no model yet', 'no model yet, and others set up', 'long names', 'a choice on its way', 'a choice not sent', 'not connected any more', 'adding a model', 'security keys', 'security keys, not read', 'usage and limits'):
            self.reach(f'connected, general, {state}', False)
            self.assertEqual(self.page.evaluate(SMALL), [], state)
            self.assertEqual(self.page.evaluate("() => { const pane = document.querySelector('.settings-pane'); return [pane.scrollWidth - pane.clientWidth, document.documentElement.scrollWidth - innerWidth]; }"), [0, 0], state)

    def test_what_is_kept_changes_under_a_button_held_down(self):
        self.open()
        self.reach('connected, data controls')
        self.page.locator('#data-reset').scroll_into_view_if_needed()
        box = self.page.locator('#data-reset').bounding_box()
        self.page.evaluate("() => { window.__held = [...document.querySelectorAll('.data-controls-stack :is(button, a)')]; }")
        self.page.mouse.move(box['x'] + 20, box['y'] + box['height'] / 2)
        self.page.mouse.down()
        self.page.evaluate("() => { Object.assign(window.__keeps, { items: 13, used: 2.5e9, files: [] }); }")
        self.page.wait_for_function("() => ['13 memories, 3.4 KB.', '2.5 GB of it in use', 'No files.'].every(words => document.querySelector('.data-controls-stack').textContent.includes(words))")
        self.assertTrue(self.page.evaluate("() => { const now = [...document.querySelectorAll('.data-controls-stack :is(button, a)')]; return now.length === window.__held.length && now.every((node, place) => node === window.__held[place]); }"))
        self.page.mouse.up()
        self.page.wait_for_function("() => document.querySelector('.settings-pane').dataset.detail === 'data-reset'")

    def test_a_file_given_to_the_agent_is_removed_with_the_keyboard(self):
        self.open()
        self.reach('connected, given to the agent')
        self.page.evaluate("() => document.querySelector('.artifact-card .menu > summary').focus()")
        self.page.keyboard.press('Enter')
        # The arrow keys walk a menu; Tab closes it.
        self.page.keyboard.press('ArrowDown')
        self.assertEqual(self.page.evaluate("() => [document.activeElement.closest('.menu') !== null, document.activeElement.textContent]"), [True, 'Remove'])
        self.page.keyboard.press('Enter')
        self.page.wait_for_function("() => document.querySelector('dialog') !== null")
        self.assertIn('This can\u2019t be undone.', self.page.evaluate("() => document.querySelector('dialog').textContent"))
        self.assertEqual(self.page.evaluate('() => window.__keeps.asked'), [])
        self.tab_to('dialog .button.danger')
        self.page.keyboard.press('Enter')
        self.page.wait_for_function("() => document.querySelectorAll('.artifact-card').length === 1")
        self.assertEqual(self.page.evaluate('() => window.__keeps.asked.map(name => name.slice(0, 4))'), ['0002'])
        # The card went with its menu: the keyboard goes on from the page.
        self.assertEqual(self.focused(), 'main')

    def test_memories_are_imported_once_they_have_been_seen(self):
        self.open()
        self.reach('connected, import memory')
        self.page.evaluate("() => document.querySelector('#field-body').focus()")
        self.page.keyboard.insert_text('# Notes\n- Has a cat.\n- Likes tea.')
        self.page.evaluate("() => document.querySelector('.memory-import-dialog [type=submit]').focus()")
        self.page.keyboard.press('Enter')
        self.page.wait_for_function("() => [...document.querySelectorAll('dialog button')].some(node => node.textContent === 'Add 2 memories')")
        self.assertEqual(self.page.evaluate('() => window.__keeps.asked.map(([, confirm]) => confirm)'), [False])
        # A no gives the keyboard back to the button, and so does a refusal.
        self.tab_to('.confirm-dialog .dialog-actions .button')
        self.page.keyboard.press('Enter')
        self.page.wait_for_function("() => document.querySelector('.confirm-dialog') === null && !document.querySelector('.memory-import-dialog [type=submit]').hasAttribute('aria-disabled')")
        self.assertEqual(self.on_review(), [True, None])
        self.page.evaluate("() => { const port = window.__app.adapter.memoryDetails, save = port.saveDocument; port.saveDocument = async () => { port.saveDocument = save; return { kind: 'failed', message: 'Not connected.' }; }; }")
        self.page.keyboard.press('Enter')
        self.page.wait_for_function("() => [...document.querySelectorAll('.toast')].some(node => node.textContent.includes('Not connected.'))")
        self.assertEqual(self.on_review(), [True, None])
        self.page.evaluate("() => { window.__keeps.asked.length = 0; }")
        self.page.keyboard.press('Enter')
        self.page.wait_for_function("() => [...document.querySelectorAll('dialog button')].some(node => node.textContent === 'Add 2 memories')")
        self.page.evaluate("() => [...document.querySelectorAll('dialog button')].find(node => node.textContent === 'Add 2 memories').focus()")
        self.page.keyboard.press('Enter')
        self.page.wait_for_function("() => document.querySelector('.memory-import-dialog') === null")
        self.assertEqual(self.page.evaluate('() => window.__keeps.asked.at(-1)'), ['# Memory\n\n## About you\n\n- Lives in York. <!-- m:user/m1 -->\n\n## About you\n\n- Has a cat.\n- Likes tea.\n', True])

    def on_review(self):
        """Whether the import's button has the keyboard, and what it says of being busy."""
        return self.page.evaluate("() => { const button = document.querySelector('.memory-import-dialog [type=submit]'); return [document.activeElement === button, button.getAttribute('aria-disabled')]; }")

    def test_every_memory_of_a_long_import_is_reached_with_the_keyboard(self):
        self.open()
        self.reach('connected, import memory, what is added')
        self.assertEqual(self.page.evaluate("() => document.querySelectorAll('.import-review li').length"), 62)
        self.tab_to('.import-review')
        self.page.keyboard.press('End')
        # The last of them, the one left out as kept already, is in sight.
        self.page.wait_for_function("""() => {
            const list = document.querySelector('.import-review').getBoundingClientRect(), last = [...document.querySelectorAll('.import-review li')].at(-1), box = last.getBoundingClientRect();
            return last.textContent === 'Lives in York.' && box.top >= list.top && box.bottom <= list.bottom + 1;
        }""")
        # Closed without a yes, nothing is saved and what was typed stays.
        self.page.keyboard.press('Escape')
        self.page.wait_for_function("() => document.querySelector('.import-review') === null && !document.querySelector('.memory-import-dialog [type=submit]').hasAttribute('aria-disabled')")
        self.assertEqual(self.on_review(), [True, None])
        self.assertEqual(self.page.evaluate('() => window.__keeps.asked.map(([, confirm]) => confirm)'), [False])
        self.assertIn('Has two cats.', self.page.evaluate("() => document.querySelector('.memory-import-dialog #field-body').value"))

    def test_the_inbox_opens_whole_and_is_read_again_as_the_owner_comes_to_it(self):
        self.open()
        self.reach('connected, given to the agent')
        self.assertEqual(self.page.evaluate("() => window.__keeps.looked.splice(0)"), ['inbox'])
        for leave, link in (("window.__app.openSettings('data')", '#kept-open-inbox'), ("window.__app.navigate('library')", '.navigation-panel .nav-item:has-text("Given to the agent")')):
            self.page.evaluate("() => { window.__app.ui.navSearch = 'budget'; %s; window.__keeps.looked.length = 0; }" % leave)
            self.page.locator(link).click()
            self.page.wait_for_function("() => document.querySelectorAll('.given-cards .artifact-card').length === 2")
            self.assertEqual(self.page.evaluate("() => [window.__app.ui.navSearch, window.__keeps.looked.includes('inbox')]"), ['', True])
        # Back at the window, it's read again.
        self.page.evaluate("() => { window.__keeps.looked.length = 0; window.dispatchEvent(new Event('focus')); }")
        self.assertEqual(self.page.evaluate("() => window.__keeps.looked"), ['inbox'])

    # A card that waits is said.

    # What the agent gave (#521).

    def given(self, state='given by the agent'):
        self.open()
        self.reach(state)
        self.page.evaluate('() => document.activeElement.blur()')

    def inside(self):
        return self.page.evaluate("""() => {
            const box = document.querySelector('#look-f1-text'), open = document.querySelector('#look-f1-open');
            return [open.ariaExpanded, box && Math.round(box.scrollTop), Math.round(open.getBoundingClientRect().top)];
        }""")

    def test_the_owner_looks_inside_a_file_with_the_keyboard(self):
        self.given()
        self.assertEqual(self.page.evaluate('() => window.__given.asked'), [])
        self.tab_to('#look-f1-open')
        self.assertEqual(self.page.evaluate('() => document.activeElement.ariaLabel'), 'Look inside notes-from-the-long-weekend-away-with-everything-in-them.md')
        # Read while the page is drawn anew, it keeps the keyboard, and what's in sight stays where it is.
        self.page.evaluate('() => { window.__given.hold = new Promise(done => { window.__given.go = done; }); }')
        before = self.inside()
        self.page.keyboard.press('Enter')
        self.redraw()
        self.assertEqual(self.page.evaluate("() => document.querySelector('#look-f1').textContent"), 'Reading and checking it\u2026')
        self.page.evaluate('() => window.__given.go()')
        self.page.wait_for_selector('#look-f1-text')
        self.redraw()
        self.assertEqual(self.focused(), 'look-f1-open')
        after = self.inside()
        self.assertEqual(after[:2], ['true', 0])
        self.assertAlmostEqual(after[2], before[2], delta=2)
        self.assertEqual(self.page.evaluate('() => window.__given.asked'), [['look', 'f1']])
        # The box is scrolled by the keyboard, and a redraw leaves it, and the keyboard, there.
        self.page.keyboard.press('Tab')
        self.assertEqual(self.focused(), 'given-download-f1')
        self.page.keyboard.press('Tab')
        self.page.keyboard.press('Tab')
        self.assertEqual(self.focused(), 'look-f1-text')
        self.page.keyboard.press('PageDown')
        self.page.wait_for_function("() => document.querySelector('#look-f1-text').scrollTop > 100")
        # Once it no longer moves: its place is the same for ten frames.
        self.page.evaluate("""() => new Promise(done => {
            const box = document.querySelector('#look-f1-text');
            let last = -1, same = 0;
            const look = () => { same = box.scrollTop === last ? same + 1 : 0; last = box.scrollTop; if (same < 10) requestAnimationFrame(look); else done(); };
            look();
        })""")
        scrolled = self.inside()[1]
        for _ in range(3):
            self.redraw()
        self.assertEqual((self.focused(), self.inside()[1]), ('look-f1-text', scrolled))
        # Closed again by the same button, which keeps the keyboard.
        self.tab_to('#look-f1-open', back=True)
        self.page.keyboard.press('Space')
        self.redraw()
        self.assertEqual((self.focused(), self.inside()[:2]), ('look-f1-open', ['false', None]))

    def test_a_file_is_downloaded_with_one_press_and_from_its_menu_with_the_keyboard(self):
        self.given()
        self.tab_to('#given-download-f1')
        self.page.keyboard.press('Enter')
        self.redraw()
        self.assertEqual((self.focused(), self.page.evaluate('() => window.__given.asked.splice(0)')), ('given-download-f1', [['download', 'f1']]))
        self.tab_to('#given-menu-f1 > summary')
        self.page.keyboard.press('Enter')
        self.redraw()
        is_open = "() => document.querySelector('#given-menu-f1').open"
        self.assertTrue(self.page.evaluate(is_open))
        self.page.keyboard.press('ArrowDown')
        self.assertEqual(self.page.evaluate('() => document.activeElement.textContent'), 'Download')
        self.page.keyboard.press('Tab')
        self.assertFalse(self.page.evaluate(is_open))
        self.tab_to('#given-menu-f1 > summary', back=True)
        self.page.keyboard.press('Enter')
        self.page.keyboard.press('ArrowDown')
        self.page.keyboard.press('Enter')
        self.assertEqual(self.page.evaluate('() => window.__given.asked'), [['download', 'f1']])

    def test_a_look_in_the_library_is_its_dialogs_and_not_the_chats(self):
        self.given('given by the agent, in the library, looking inside')
        self.page.keyboard.press('Escape')
        self.page.wait_for_function('() => window.__given.looks.size === 0')
        self.page.evaluate("() => { document.querySelector('#given-open-f1').click(); document.querySelector('#given-look-f1-open').click(); }")
        self.page.wait_for_selector('#given-look-f1-text')
        self.page.evaluate("() => { window.__app.dialogs.closeAll(); window.__app.navigate('chat', 'main'); }")
        self.assertEqual(self.inside()[:2], ['false', None])
        self.page.wait_for_function('() => window.__given.looks.size === 0')

    def test_a_message_sent_from_an_open_look_takes_the_chat_to_its_end(self):
        self.given('given by the agent, looking inside')
        self.page.fill('#message-input', 'Thanks for these')
        self.page.focus('#message-input')
        self.page.keyboard.press('Enter')
        self.page.wait_for_function("() => document.querySelector('.chat-column').textContent.includes('Thanks for these')")
        self.redraw()
        self.assertTrue(self.page.evaluate("() => document.querySelector('#look-f1-text') !== null"))
        self.assertLess(self.page.evaluate("() => { const box = document.querySelector('.chat-scroll'); return box.scrollHeight - box.scrollTop - box.clientHeight; }"), 2)

    def test_a_hostile_file_draws_only_its_words(self):
        for state, box in [('given by the agent, looking inside', '#look-f1-text'), ('given by the agent, in the library, looking inside', '#given-look-f1-text')]:
            with self.subTest(state):
                self.given(state)
                # A picture of the test's own has failed by now, so one that the file made would have too.
                self.page.evaluate("() => new Promise(done => { const own = new Image(); own.onerror = own.onload = () => setTimeout(done); own.src = 'x'; })")
                drawn = self.page.evaluate("""box => {
                    const words = document.querySelector(box), pre = words.firstElementChild;
                    return { made: [...words.querySelectorAll('*')].map(node => node.localName), nodes: [...pre.childNodes].map(node => node.nodeType), text: pre.textContent, hit: window.__hit ?? null,
                        label: words.previousElementSibling.textContent, held: words.contains(words.previousElementSibling) };
                }""", box)
                self.assertEqual((drawn['made'], drawn['nodes'], drawn['hit']), (['pre'], [3], None))
                self.assertIn('<img src=x onerror="window.__hit = 1">\n<script>window.__hit = 1</script>\n[a link](https://example.test) and \u27e8U+202E\u27e9back\u27e8U+202C\u27e9 again', drawn['text'])
                self.assertEqual((drawn['label'], drawn['held']), ('Preview of a file from the agent. Only its start is shown.', False))

    def test_a_look_and_a_block_of_code_stay_within_a_phone(self):
        for motion in ('no-preference', 'reduce'):
            for theme in ('dark', 'light'):
                with self.subTest(theme=theme, motion=motion):
                    self.open(390, 844, theme)
                    self.page.emulate_media(reduced_motion=motion)
                    self.reach('given by the agent, looking inside', False)
                    wide, code, box = self.page.evaluate("""() => {
                        const of = sought => document.querySelector(sought), code = of('.code-block-text'), box = of('#look-f1-text');
                        return [[document.documentElement, of('.chat-scroll')].map(node => node.scrollWidth - node.clientWidth), [code.scrollWidth > code.clientWidth, code.getBoundingClientRect().right <= innerWidth], [box.scrollWidth - box.clientWidth, box.scrollHeight > box.clientHeight, box.getBoundingClientRect().right <= innerWidth]];
                    }""")
                    self.assertEqual((wide, code, box), ([0, 0], [True, True], [0, True, True]))

    def heard(self):
        return self.page.evaluate('async () => { await new Promise(requestAnimationFrame); await new Promise(done => setTimeout(done, 30)); return window.__heard.splice(0); }')

    def test_a_waiting_card_is_said_once(self):
        self.open()
        # Where it's heard: there before its words are, off the page, not hidden, and in reach.
        self.assertEqual(self.page.evaluate("""() => {
            const region = document.querySelector('#waiting-cards'), { display, visibility } = getComputedStyle(region);
            return [region.ariaLive, display !== 'none' && visibility === 'visible', region.closest('[inert], [aria-hidden=true], dialog, #app') === null, region.getBoundingClientRect().width <= 1, region.textContent];
        }"""), ['polite', True, True, True, ''])
        self.page.evaluate(HEARD)
        self.page.evaluate("() => window.__app.approvals.port.preview('network', 'reference')")
        self.assertEqual(self.heard(), ['Task approval needed. Access packages.example.test. hatchling wants to download software needed for this task.'])
        for _ in range(5):
            self.redraw()
        self.page.evaluate("() => { window.__app.navigate('goals'); window.__app.navigate('chat', 'main'); window.__app.navigate('chat', 'reference'); }")
        self.assertEqual(self.heard(), [])
        # Answered, it's gone from there too, without a word.
        self.settle()
        self.page.evaluate("() => document.querySelector('[id^=approval-deny-]').click()")
        self.page.wait_for_function("() => document.querySelector('[data-task-approval]') === null")
        self.assertEqual(self.heard(), [])
        self.assertEqual(self.page.evaluate("() => document.querySelector('#waiting-cards').textContent"), '')
        # The same words again are another card.
        self.ask('network')
        self.assertEqual(len(self.heard()), 1)

    def test_a_card_of_another_chat_is_said_as_it_comes_and_not_as_the_chat_is_opened(self):
        self.open()
        self.page.evaluate(HEARD)
        self.ask('multiple', 'main')
        said = self.heard()
        self.assertEqual([each.endswith(' In Main chat.') for each in said], [True, True], said)
        self.page.evaluate("() => window.__app.navigate('chat', 'main')")
        self.redraw()
        self.assertEqual(self.page.evaluate("() => document.querySelectorAll('[data-task-approval]').length"), 1)
        self.assertEqual(self.heard(), [])

    def test_a_card_that_comes_behind_a_dialog_is_said_as_it_closes(self):
        self.open()
        self.page.evaluate(HEARD)
        self.page.evaluate("() => window.__app.openSettings('general')")
        self.ask('network')
        # What's outside a dialog is out of a screen reader's reach.
        self.assertEqual(self.heard(), [])
        self.page.keyboard.press('Escape')
        self.assertEqual(len(self.heard()), 1)
        self.redraw()
        self.assertEqual(self.heard(), [])

    def test_a_purchase_that_waits_is_said(self):
        self.open()
        self.page.evaluate(HEARD)
        self.page.evaluate("() => window.__app.run({ type: 'demo.scenario', scenario: 'purchase' }, true)")
        said = self.heard()
        self.assertEqual(len(said), 1, said)
        self.assertIn('Review purchase', said[0])
        self.redraw()
        self.assertEqual(self.heard(), [])


if __name__ == '__main__':
    unittest.main(verbosity=2)
