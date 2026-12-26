// Files dropped on the chat or pasted into it, and one dropped elsewhere
// kept from being opened in the app's place (#612).
import test from 'node:test';
import assert from 'node:assert/strict';
class FakeNode extends EventTarget {
    dataset = {};
    inside = [];
    classes = new Set();
    classList = { toggle: (name, isOn) => { isOn ? this.classes.add(name) : this.classes.delete(name); } };
    contains(node) { return this.inside.includes(node); }
}
globalThis.Node = FakeNode;
const { guardDrops, pasted, takeDrops } = await import('../../dist/app/features/chat/file-drop.js');
const item = (name, isDirectory = false) => ({ kind: 'file', getAsFile: () => new File(['x'], name), webkitGetAsEntry: () => ({ isDirectory }) });
/** What's dragged: `items`, or words. */
const dragged = (...items) => ({ types: items.length > 0 ? ['Files'] : ['text/plain'], items: [{ kind: 'string', getAsFile: () => null, webkitGetAsEntry: () => null }, ...items], dropEffect: 'none' });
const fire = (target, name, fields) => {
    const event = Object.assign(new Event(name, { cancelable: true }), fields);
    target.dispatchEvent(event);
    return event;
};
function chat() {
    const view = new FakeNode(), taken = [], folders = [];
    takeDrops(view, 'Drop files here', files => taken.push(files.map(file => file.name)), () => folders.push(1));
    return { view, taken, folders };
}
test('files dropped on the chat are taken together, and a folder is said to be none', () => {
    const { view, taken, folders } = chat();
    assert.equal(view.dataset.drop, 'Drop files here');
    const dataTransfer = dragged(item('a.txt'), item('b.txt'));
    assert.equal(fire(view, 'dragover', { dataTransfer }).defaultPrevented, true, 'without it the browser takes no drop');
    assert.deepEqual([dataTransfer.dropEffect, view.classes.has('is-dropping')], ['copy', true]);
    // On to something in the chat isn't out of it.
    const part = new FakeNode();
    view.inside.push(part);
    fire(view, 'dragleave', { relatedTarget: part });
    assert.equal(view.classes.has('is-dropping'), true);
    fire(view, 'dragleave', { relatedTarget: null });
    assert.equal(view.classes.has('is-dropping'), false);
    fire(view, 'dragover', { dataTransfer });
    assert.equal(fire(view, 'drop', { dataTransfer }).defaultPrevented, true);
    assert.deepEqual([taken.splice(0), folders, view.classes.has('is-dropping')], [[['a.txt', 'b.txt']], [], false]);
    fire(view, 'drop', { dataTransfer: dragged(item('folder', true), item('c.txt')) });
    fire(view, 'drop', { dataTransfer: dragged(item('folder', true)) });
    assert.deepEqual([taken, folders.length], [[['c.txt']], 2]);
});
test('where no files are taken, that’s said once, whatever was dropped or pasted', () => {
    for (const items of [[item('a.txt')], [item('folder', true)], [item('folder', true), item('c.txt')]]) {
        const view = new FakeNode();
        let said = 0;
        takeDrops(view, 'Files go in the main chat', null, () => { said++; });
        fire(view, 'drop', { dataTransfer: dragged(...items) });
        assert.equal(said, 1);
        fire(view, 'paste', { clipboardData: clipboard(['Files'], '', ...items) });
        assert.equal(said, 2);
    }
});
test('words dragged over the chat are left to the browser', () => {
    const { view, taken } = chat();
    assert.deepEqual(['dragover', 'drop'].map(name => fire(view, name, { dataTransfer: dragged() }).defaultPrevented), [false, false]);
    assert.deepEqual([taken, view.classes.size], [[], 0]);
});
const clipboard = (types, words, ...items) => ({ types, items, getData: type => type === 'text/plain' ? words : '' });
test('a file or a screenshot is pasted as a file; copied words stay words, though a picture of them comes along', () => {
    const picture = item('image.png');
    const names = data => { const { files, hasFolder, hasWords } = pasted(data); return [files.map(file => file.name).join(), hasFolder, hasWords]; };
    assert.deepEqual(names(clipboard(['Files'], '', picture)), ['image.png', false, false]);
    assert.deepEqual(names(clipboard(['text/html', 'Files'], '', picture)), ['image.png', false, false], 'a picture copied from a page');
    assert.deepEqual(names(clipboard(['text/plain', 'text/html', 'Files'], 'A1', picture)), ['', false, false], 'cells of a spreadsheet');
    assert.deepEqual(names(clipboard(['text/plain', 'text/rtf', 'Files'], 'Words', picture)), ['', false, false]);
    assert.deepEqual(names(null), ['', false, false]);
    assert.deepEqual(names(clipboard(['Files'], '', item('a-folder', true))), ['', true, false]);
    // What a file is called, or where it is, isn't the owner's words.
    const [one, two] = [item('my notes.txt'), item('two.txt')];
    for (const words of ['my notes.txt', 'C:\\Users\\me\\my notes.txt', '/home/me/my notes.txt', 'file:///home/me/my%20notes.txt', ' my notes.txt\r\n/tmp/two.txt\n'])
        assert.equal(names(clipboard(['text/plain', 'Files'], words, one, two))[2], false, words);
    for (const words of ['Look at this', 'see my notes.txt', 'my notes.txt\nis the one', 'look in docs/two.txt', '/100% sure'])
        assert.equal(names(clipboard(['text/plain', 'Files'], words, one, two))[2], true, words);
});
test('words pasted beside a file go in the message, the files after them; a folder is said to be none', async () => {
    const picture = item('image.png');
    const { view, taken, folders } = chat();
    assert.equal(fire(view, 'paste', { clipboardData: clipboard(['text/plain'], 'Words') }).defaultPrevented, false);
    assert.equal(fire(view, 'paste', { clipboardData: clipboard(['Files'], '', picture) }).defaultPrevented, true);
    assert.deepEqual(taken.splice(0), [['image.png']]);
    assert.equal(fire(view, 'paste', { clipboardData: clipboard(['text/plain', 'Files'], 'My words', picture) }).defaultPrevented, false, 'the browser puts them in');
    assert.deepEqual(taken, [], 'the box isn’t drawn anew before they are');
    await new Promise(resolve => setTimeout(resolve, 5));
    assert.deepEqual([taken, folders], [[['image.png']], []]);
    assert.equal(fire(view, 'paste', { clipboardData: clipboard(['Files'], '', item('a-folder', true)) }).defaultPrevented, true);
    assert.deepEqual([taken.length, folders], [1, [1]]);
});
test('a file dropped anywhere else isn\'t opened in the app\'s place', () => {
    const page = new FakeNode();
    const end = guardDrops(page);
    for (const name of ['dragover', 'drop']) {
        const dataTransfer = { ...dragged(item('a.txt')), dropEffect: 'copy' };
        assert.deepEqual([fire(page, name, { dataTransfer }).defaultPrevented, dataTransfer.dropEffect], [true, 'none']);
        assert.equal(fire(page, name, { dataTransfer: dragged() }).defaultPrevented, false, 'words are left alone');
    }
    // What took it already said so.
    const taken = Object.assign(new Event('dragover', { cancelable: true }), { dataTransfer: { ...dragged(item('a.txt')), dropEffect: 'copy' } });
    taken.preventDefault();
    page.dispatchEvent(taken);
    assert.equal(taken.dataTransfer.dropEffect, 'copy');
    end();
    assert.equal(fire(page, 'drop', { dataTransfer: dragged(item('a.txt')) }).defaultPrevented, false);
});
