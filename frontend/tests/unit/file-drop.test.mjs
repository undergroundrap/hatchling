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
test('words dragged over the chat are left to the browser', () => {
    const { view, taken } = chat();
    assert.deepEqual(['dragover', 'drop'].map(name => fire(view, name, { dataTransfer: dragged() }).defaultPrevented), [false, false]);
    assert.deepEqual([taken, view.classes.size], [[], 0]);
});
const clipboard = (types, words, ...files) => ({ types, files, getData: type => type === 'text/plain' ? words : '' });
test('a file or a screenshot is pasted as a file; copied words stay words, though a picture of them comes along', () => {
    const picture = new File(['x'], 'image.png');
    const names = data => pasted(data).map(file => file.name);
    assert.deepEqual(names(clipboard(['Files'], '', picture)), ['image.png']);
    assert.deepEqual(names(clipboard(['text/html', 'Files'], '', picture)), ['image.png'], 'a picture copied from a page');
    assert.deepEqual(names(clipboard(['text/plain', 'Files'], 'C:\\notes.txt', picture)), ['image.png'], 'a file, with where it is');
    assert.deepEqual(names(clipboard(['text/plain', 'text/html', 'Files'], 'A1', picture)), [], 'cells of a spreadsheet');
    assert.deepEqual(names(clipboard(['text/plain', 'text/rtf', 'Files'], 'Words', picture)), []);
    assert.deepEqual(names(null), []);
    const { view, taken } = chat();
    assert.equal(fire(view, 'paste', { clipboardData: clipboard(['text/plain'], 'Words') }).defaultPrevented, false);
    assert.equal(fire(view, 'paste', { clipboardData: clipboard(['Files'], '', picture) }).defaultPrevented, true);
    assert.deepEqual(taken, [['image.png']]);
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
