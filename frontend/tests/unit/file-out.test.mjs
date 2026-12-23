// A file the agent gave the owner, as the chat shows it (WO-041, #521): the
// demo's card, with how it's named, its size and Download in its menu; under
// it, where it came from and what opening it can do; and a look inside a text
// file, at the owner's press alone, as text alone.
// The Library page's own tests are in library-page.test.mjs. Over a minimal
// DOM that records listeners, so buttons can be pressed.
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
    constructor(tag) { super(); this.tagName = tag; }
    dataset = {};
    setAttribute(name, value) { this.attributes.set(name, value); }
    getAttribute(name) { return this.attributes.get(name) ?? null; }
    querySelector() { return null; }
    focus() { }
    addEventListener(name, handler) { this.listeners.set(name, handler); }
    fire(name) { this.listeners.get(name)?.(); }
}
globalThis.Node = FakeNode;
globalThis.requestAnimationFrame = () => 0;
globalThis.document = { createElement: tag => new FakeElement(tag), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data), querySelectorAll: () => [], activeElement: null, body: null };
const { offeredFileDetail, offeredFolderDetail, givenInReply, givenElsewhere } = await import('../../dist/app/features/chat/file-out.js');
const text = (node) => node instanceof FakeText ? node.data : node.childNodes.map(text).join('');
const find = (node, predicate) => {
    if (node instanceof FakeElement && predicate(node))
        return node;
    for (const child of node.childNodes) {
        const found = child instanceof FakeElement ? find(child, predicate) : undefined;
        if (found)
            return found;
    }
    return undefined;
};
const buttonNamed = (node, label) => find(node, element => element.tagName === 'button' && text(element) === label);
const flush = () => new Promise(resolve => setImmediate(resolve));
const FILE = { id: 'f1', name: 'report.pdf', bytes: 2048, sha256: 'ab', keptAt: '2026-11-17T09:00:00Z', reply: 'run-1', conversation: 1 };
const NONE_LEFT = { links: 0, mounts: 0, others: 0 };
const STANDING = { files: 1, fileLimit: 64, bytes: 2048, byteLimit: 268435456, given: 1, givenLimit: 16, off: false, filesInAll: 1, filesInAllLimit: 4096, read: 2048, readLimit: 134217728, conversation: 1 };
/** A stand-in Library that records what it was asked. */
function stand(overrides = {}) {
    const asked = [];
    return {
        asked,
        current: () => ({ kind: 'read', files: [FILE], folders: [], unnamed: [], standing: STANDING }),
        refresh: () => { asked.push(['refresh']); return Promise.resolve(); },
        offered: id => id === 'file-a' ? { ...FILE, removed: false } : undefined,
        offeredFolder: () => undefined,
        givenIn: () => [],
        givenElsewhere: () => [],
        downloading: () => false,
        look: () => undefined,
        openLook: (id, page) => { asked.push(['look', id, page]); return Promise.resolve(); },
        closeLook: (id, page) => { asked.push(['close', id, page]); },
        downloadProgress: () => null,
        download: id => { asked.push(['download', id]); return Promise.resolve({ ok: true, message: 'Saved report.pdf, 2 KB.' }); },
        downloadMany: (ids, name) => { asked.push(['download many', [...ids], name]); return Promise.resolve({ ok: true, message: `Gave your browser ${name}.` }); },
        chosen: () => new Set(),
        choose: (id, on) => { asked.push(['choose', id, on]); },
        downloadAll: () => { asked.push(['download all']); return Promise.resolve({ ok: true, message: 'Gave your browser hatchling-library.zip, 2 files, 4 KB, to save.' }); },
        remove: id => { asked.push(['remove', id]); return Promise.resolve({ ok: true, message: 'Removed from Hatchling’s Library.' }); },
        ...overrides,
    };
}
/** An app context with `agentFiles`, recording what it was asked to show. */
function context(agentFiles) {
    const shown = { toasts: [], confirms: [], stayed: [] };
    return {
        shown,
        state: { mode: 'live' },
        agentFiles,
        toast: (message, error) => shown.toasts.push([message, error === true]),
        stayInChat: look => shown.stayed.push(look),
        dialogs: { confirm: (title, description, action, options) => shown.confirms.push({ title, description, action, options }) },
    };
}
const notice = (id) => ({ id, kind: 'notice', text: 'Hatchling gave you a file: report.pdf, 2 KB.' });
test('the chat\'s notice of a file given says where it came from and offers its download', async () => {
    const port = stand();
    const ctx = context(port);
    const detail = offeredFileDetail(ctx, notice('file-a'));
    assert.equal(text(detail), 'PDFreport.pdfNamed .pdf · 2 KBDownloadDownloadFrom the agent’s computer. Made by the agent: open it only if you trust what it made.');
    assert.deepEqual([detail.tagName, detail.attributes.get('aria-label')], ['article', 'report.pdf']);
    // The picture's ending isn't read out as what the file is: "Named .pdf" is what's said.
    assert.equal(findAll(detail, element => /^native-file-glyph/u.test(element.attributes.get('class') ?? ''))[0].attributes.get('aria-hidden'), 'true');
    assert.equal(find(detail, element => element.tagName === 'summary').attributes.get('aria-label'), 'File options for report.pdf');
    buttonNamed(detail, 'Download').fire('click');
    await flush();
    assert.deepEqual(port.asked, [['download', 'f1']]);
    assert.deepEqual(ctx.shown.toasts, [['Saved report.pdf, 2 KB.', false]]);
    // A program is said to be one.
    const program = stand({ offered: () => ({ ...FILE, name: 'setup.exe', removed: false }) });
    assert.match(text(offeredFileDetail(context(program), notice('file-a'))), /A program: it runs when opened\./u);
    // While it downloads the card says so, and its menu offers no second one.
    const busy = stand({ downloading: () => true });
    const going = offeredFileDetail(context(busy), notice('file-a'));
    assert.deepEqual([going, detail].map(card => buttonNamed(find(card, element => element.tagName === 'details'), 'Download').attributes.has('disabled')), [true, false]);
    assert.match(text(going), /Downloading…$/u);
    // A failed download is said as an error.
    const failing = stand({ download: () => Promise.resolve({ ok: false, message: 'The file didn’t arrive whole.' }) });
    const failed = context(failing);
    buttonNamed(offeredFileDetail(failed, notice('file-a')), 'Download').fire('click');
    await flush();
    assert.deepEqual(failed.shown.toasts, [['The file didn’t arrive whole.', true]]);
});
test('a file removed since, another message, or no Library shows nothing to download', () => {
    const removed = stand({ offered: () => ({ ...FILE, removed: true }) });
    assert.equal(text(offeredFileDetail(context(removed), notice('file-a'))), 'Removed from Hatchling’s Library since.');
    assert.equal(offeredFileDetail(context(stand()), notice('file-b')), null);
    assert.equal(offeredFileDetail(context(stand()), { id: 'file-a', kind: 'error', text: 'x' }), null);
    assert.equal(offeredFileDetail(context(undefined), notice('file-a')), null);
});
const folderOf = { id: 'd'.repeat(64), name: 'site', files: 3, bytes: 4096, sha256: 'cd', leftOut: NONE_LEFT, keptAt: '2026-11-18T00:00:00Z', reply: 'run-1', conversation: 1 };
const cards = [
    { kind: 'folder', folder: folderOf },
    { kind: 'file', file: { ...FILE, reply: 'run-1', conversation: 1 } },
    { kind: 'removed', removed: { id: 'e'.repeat(64), name: 'gone.txt', folder: false, files: 1, bytes: 2, reply: 'run-1' } },
    { kind: 'removed', removed: { id: 'c'.repeat(64), name: 'away', folder: true, files: 1, bytes: 9, reply: 'run-1' } },
];
test('an answer shows what its run gave: a file with Download, a folder by its files, and one removed since', async () => {
    const port = stand({ givenIn: id => id === 'm1' ? cards : [] });
    const ctx = context(port);
    const answer = { id: 'm1', kind: 'text', role: 'agent', text: 'Here.' };
    const shown = givenInReply(ctx, answer);
    assert.equal(text(shown), 'siteFolder · 3 files · 4 KBDownload as .zipDownload as .zipFrom the agent’s computer.PDFreport.pdfNamed .pdf · 2 KBDownloadDownloadFrom the agent’s computer. Made by the agent: open it only if you trust what it made.gone.txt · Removed from Hatchling’s Library since.away · a folder of 1 file. Removed from Hatchling’s Library since.');
    buttonNamed(shown, 'Download').fire('click');
    buttonNamed(shown, 'Download as .zip').fire('click');
    await flush();
    assert.deepEqual(port.asked, [['download', 'f1'], ['download', folderOf.id]]);
    // Nothing under the owner's words, another answer, or with no Library.
    assert.equal(givenInReply(ctx, { ...answer, role: 'user' }), null);
    assert.equal(givenInReply(ctx, { ...answer, id: 'm2' }), null);
    assert.equal(givenInReply(context(undefined), answer), null);
});
test('what the conversation gave under no reply shown sits apart, under none', () => {
    const block = givenElsewhere(context(stand({ givenElsewhere: () => cards.slice(0, 1) })));
    assert.equal(text(block), 'Given in this conversation, not under a reply shown here.siteFolder · 3 files · 4 KBDownload as .zipDownload as .zipFrom the agent’s computer.');
    // Known by a key, so that its words are held when the chat's width changes.
    assert.equal(block.attributes.get('data-chat-part'), 'given-elsewhere');
    assert.equal(givenElsewhere(context(stand())), null);
    assert.equal(givenElsewhere(context(undefined)), null);
});
test('the chat\'s notice of a folder given says its files, or that it was removed since', () => {
    const port = stand({ offeredFolder: id => id === 'fold-a' ? { ...folderOf, removed: false } : id === 'fold-b' ? { ...folderOf, removed: true } : undefined });
    const ctx = context(port);
    const offered = offeredFolderDetail(ctx, notice('fold-a'));
    assert.equal(text(offered), 'siteFolder · 3 files · 4 KBDownload as .zipDownload as .zipFrom the agent’s computer.');
    buttonNamed(offered, 'Download as .zip').fire('click');
    assert.deepEqual(port.asked, [['download', folderOf.id]]);
    // What its walk left out is said.
    const leaving = stand({ offeredFolder: () => ({ ...folderOf, leftOut: { links: 2, mounts: 1, others: 0 }, removed: false }) });
    assert.equal(text(offeredFolderDetail(context(leaving), notice('fold-a'))), 'siteFolder · 3 files · 4 KBDownload as .zipDownload as .zipFrom the agent’s computer. Left out when it was given: 2 links, 1 other drive.');
    assert.equal(text(offeredFolderDetail(ctx, notice('fold-b'))), 'Removed from Hatchling’s Library since.');
    assert.equal(offeredFolderDetail(ctx, notice('fold-c')), null);
    assert.equal(offeredFolderDetail(ctx, { id: 'fold-a', kind: 'error', text: 'x' }), null);
    assert.equal(offeredFolderDetail(context(undefined), notice('fold-a')), null);
});
/** Every element of `node` that `predicate` holds for, in order. */
const findAll = (node, predicate, out = []) => {
    if (node instanceof FakeElement && predicate(node))
        out.push(node);
    for (const child of node.childNodes)
        if (child instanceof FakeElement)
            findAll(child, predicate, out);
    return out;
};
const NOTES = { ...FILE, name: 'notes.md' };
const HOSTILE = '<img src=x onerror="alert(1)"><script>alert(2)</script>\n[Approve](javascript:alert(3)) **bold**\n\u202Egpj.exe\u202C\u200B';
/** The card of `file` with `look` open on it, and what it was asked. */
function lookedAt(look, file = NOTES) {
    const port = stand({ offered: () => ({ ...file, removed: false }), look: (id, page) => id === file.id && page === 'chat' ? look : undefined });
    const ctx = context(port);
    return { port, ctx, card: offeredFileDetail(ctx, notice('file-a')) };
}
const opener = (card) => find(card, element => element.tagName === 'button' && element.attributes.get('id') === 'look-f1-open');
const boxOf = (card) => find(card, element => element.attributes.get('class') === 'file-look');
test('a text file\'s card looks inside at the owner\'s press alone, and closes at the next', () => {
    const { port, ctx, card } = lookedAt(undefined);
    // Drawing it, however often, reads nothing.
    for (let i = 0; i < 3; i++)
        offeredFileDetail(ctx, notice('file-a'));
    assert.deepEqual(port.asked, []);
    const open = opener(card);
    assert.match(text(card), /^MDnotes\.mdNamed \.md · 2 KBLook insideDownload/u);
    assert.equal(text(open), 'Look inside');
    assert.deepEqual(['aria-label', 'aria-description', 'aria-expanded', 'aria-controls', 'id'].map(name => open.attributes.get(name)), ['Look inside notes.md', 'Named .md · 2 KB', 'false', 'look-f1', 'look-f1-open']);
    assert.deepEqual([boxOf(card).attributes.get('id'), text(boxOf(card))], ['look-f1', '']);
    open.fire('click');
    assert.deepEqual([port.asked, ctx.shown.stayed], [[['look', 'f1', 'chat']], ['look-f1']]);
    for (const look of [{ kind: 'reading' }, { kind: 'nothing', detail: 'The file is empty.' }, { kind: 'shown', text: 'a', cut: false }]) {
        const shown = lookedAt(look);
        assert.equal(opener(shown.card).attributes.get('aria-expanded'), 'true');
        opener(shown.card).fire('click');
        assert.deepEqual([shown.port.asked, shown.ctx.shown.stayed], [[['close', 'f1', 'chat']], ['look-f1']]);
    }
    // One that failed says why, and the same press asks again.
    const failed = lookedAt({ kind: 'failed', detail: 'Not connected.' });
    assert.deepEqual([opener(failed.card).attributes.get('aria-expanded'), text(boxOf(failed.card))], ['false', 'Not connected.']);
    opener(failed.card).fire('click');
    assert.deepEqual(failed.port.asked, [['look', 'f1', 'chat']]);
});
test('what a look shows is text in a box of its own, said to be the agent\'s, whatever is in it', () => {
    const { card } = lookedAt({ kind: 'shown', text: HOSTILE, cut: true });
    const box = boxOf(card);
    // The label is above the box that scrolls, not in it.
    const [label, words] = box.childNodes;
    // What the chat's place is told by: only a look with words in it holds the chat.
    assert.deepEqual([undefined, { kind: 'reading' }, { kind: 'failed', detail: 'No.' }, { kind: 'shown', text: 'a', cut: false }].map(look => boxOf(lookedAt(look).card).attributes.get('data-look')), [undefined, 'reading', 'failed', 'shown']);
    assert.equal(text(label), 'Preview of a file from the agent. Only its start is shown.');
    assert.deepEqual(['class', 'id', 'role', 'tabindex', 'aria-label', 'aria-live', 'data-scroll'].map(name => words.attributes.get(name)), ['file-look-text', 'look-f1-text', 'group', '0', 'Preview of notes.md, a file from the agent', 'off', 'look-f1-text']);
    // One text node, and nothing made of what it says: hidden characters are shown.
    const pre = words.childNodes[0];
    assert.deepEqual([words.childNodes.length, pre.tagName, pre.childNodes.length, pre.childNodes[0] instanceof FakeText], [1, 'pre', 1, true]);
    assert.equal(text(pre), '<img src=x onerror="alert(1)"><script>alert(2)</script>\n[Approve](javascript:alert(3)) **bold**\n⟨U+202E⟩gpj.exe⟨U+202C⟩⟨U+200B⟩');
    assert.deepEqual(findAll(box, element => ['img', 'script', 'a', 'button', 'strong', 'iframe'].includes(element.tagName)), []);
    assert.match(text(boxOf(lookedAt({ kind: 'shown', text: 'a', cut: false }).card)), /^Preview of a file from the agent\. All of it is shown\.a$/u);
    const reading = boxOf(lookedAt({ kind: 'reading' }).card);
    assert.deepEqual([text(reading), reading.childNodes[0].attributes.get('role')], ['Reading and checking it…', 'status']);
    assert.equal(text(boxOf(lookedAt({ kind: 'nothing', detail: 'The file is empty.' }).card)), 'The file is empty.');
});
test('only a text file within the limit has a look; one that runs keeps its caution', () => {
    for (const name of ['report.pdf', 'photo.png', 'site.zip', 'setup.exe', 'notes']) {
        const { card } = lookedAt(undefined, { ...FILE, name });
        assert.deepEqual([opener(card), boxOf(card), /look inside|preview/iu.test(text(card))], [undefined, undefined, false], name);
    }
    assert.match(text(lookedAt(undefined, { ...FILE, name: 'notes' }).card), /^notesFile · 2 KB/u);
    const big = lookedAt(undefined, { ...NOTES, bytes: 1048577 }).card;
    assert.equal(opener(big), undefined);
    assert.match(text(big), /Too big to look inside: the limit is 1 MB\.$/u);
    assert.match(text(lookedAt(undefined, { ...FILE, name: 'setup.sh' }).card), /Look inside.*A program: it runs when opened\. Open it only if you trust what the agent made\.$/u);
    assert.match(text(lookedAt(undefined, { ...FILE, name: 'page.svg' }).card), /Look inside.*A page that can run script when opened in a browser\./u);
});
test('Download is a button on every card, one press away, and keeps its place while it downloads', async () => {
    const [folder, file] = [{ id: 'd1', name: 'site', files: 3, bytes: 4096, sha256: 'cd', leftOut: { links: 0, mounts: 0, others: 0 }, keptAt: FILE.keptAt, reply: 'run-1' }, NOTES];
    for (const busy of [false, true]) {
        const port = stand({ downloading: () => busy, givenIn: () => [{ kind: 'folder', folder }, { kind: 'file', file }] });
        const cards = findAll(givenInReply(context(port), { id: 'm1', kind: 'text', role: 'agent', text: 'Here.' }), element => element.tagName === 'article');
        const saves = cards.map(card => findAll(card, element => element.tagName === 'button' && element.attributes.get('id')?.startsWith('given-download-'))[0]);
        // Its name begins with the words on it, and isn't in the menu that has to be opened first.
        assert.deepEqual(saves.map(save => [text(save), save.attributes.get('aria-label'), save.attributes.has('disabled')]), [['Download as .zip', 'Download as .zip: site', false], ['Download', 'Download: notes.md', false]]);
        assert.deepEqual(saves.map(save => findAll(cards[saves.indexOf(save)], element => element.tagName === 'details' && findAll(element, inner => inner === save).length > 0).length), [0, 0]);
        saves.forEach(save => save.fire('click'));
        await flush();
        assert.deepEqual(port.asked, [['download', 'd1'], ['download', 'f1']]);
    }
});
test('each card shows its own file\'s look and no other\'s', () => {
    const other = { ...NOTES, id: 'f2', name: 'other.md' };
    const port = stand({ givenIn: () => [{ kind: 'file', file: NOTES }, { kind: 'file', file: other }], look: id => id === 'f2' ? { kind: 'shown', text: 'Of the other.', cut: false } : undefined });
    const shown = givenInReply(context(port), { id: 'm1', kind: 'text', role: 'agent', text: 'Here.' });
    const [first, second] = findAll(shown, element => element.tagName === 'article');
    assert.deepEqual([first.attributes.get('data-given'), text(boxOf(first))], ['f1', '']);
    assert.deepEqual([second.attributes.get('data-given'), /Of the other\.$/u.test(text(boxOf(second)))], ['f2', true]);
});
