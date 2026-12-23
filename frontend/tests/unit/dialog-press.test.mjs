// A dialog closes by a press beside it, begun and ended there: not by selecting
// its words and letting go outside. And the chat box, given words to go on
// from, shows where they end (#612).
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
class FakeNode {
    append() { }
}
class FakeElement extends FakeNode {
    listeners = new Map();
    style = {};
    constructor(tag) { super(); this.tagName = tag; }
    setAttribute() { }
    addEventListener(name, handler) { this.listeners.set(name, handler); }
    fire(name, event) { this.listeners.get(name)?.({ preventDefault() { }, ...event }); }
    getBoundingClientRect() { return { left: 100, right: 300, top: 100, bottom: 300 }; }
    showModal() { }
    close() { this.closed = true; }
    remove() { }
    closest() { return null; }
}
globalThis.Node = FakeNode;
Object.assign(globalThis, { HTMLElement: FakeElement, HTMLInputElement: class extends FakeElement {
    }, HTMLTextAreaElement: class extends FakeElement {
    }, HTMLSelectElement: class extends FakeElement {
    } });
globalThis.document = { createElement: tag => new FakeElement(tag), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: () => new FakeNode(), body: null, activeElement: null };
const { DialogManager } = await import('../../dist/app/components/dialog.js');
const { fitComposer, writeOn } = await import('../../dist/app/features/chat/chat.js');
/** Whether a dialog is closed by a press from `from` to `to`, each what's under it and where. */
function closes(from, to) {
    const { element } = new DialogManager(new FakeElement('div')).open('Title', new FakeElement('p'));
    const at = ([isDialog, x, y]) => ({ target: isDialog ? element : new FakeElement('textarea'), clientX: x, clientY: y });
    if (from)
        element.fire('pointerdown', at(from));
    // What was pressed and what was let go on share the dialog: the click is on it.
    element.fire('click', at(to));
    return element.closed === true;
}
test('a press beside a dialog closes it, and a drag from inside to beside it, or back, doesn’t', () => {
    const beside = [true, 20, 200], edge = [true, 110, 110], words = [false, 200, 200];
    assert.equal(closes(beside, beside), true);
    assert.equal(closes(words, beside), false);
    assert.equal(closes(edge, beside), false);
    assert.equal(closes(beside, edge), false);
    assert.equal(closes(words, words), false);
    assert.equal(closes(null, beside), false, 'a click no press began');
});
test('one that’s held stays, whatever closes the others, until what it waits for lets go', () => {
    const shown = [];
    const root = Object.assign(new FakeElement('div'), { append: dialog => shown.push(dialog), querySelectorAll: () => shown.filter(dialog => !dialog.closed) });
    const manager = new DialogManager(root);
    const [ref, other] = [manager.open('Held', new FakeElement('p')), manager.open('Other', new FakeElement('p'))];
    let opened = 0;
    ref.element.showModal = () => { opened++; };
    const leave = () => {
        const beside = { target: ref.element, clientX: 20, clientY: 200 };
        ref.element.fire('cancel');
        ref.element.fire('pointerdown', beside);
        ref.element.fire('click', beside);
        manager.closeAll();
    };
    ref.hold(true);
    leave();
    assert.equal(ref.element.closed, undefined);
    assert.equal(other.element.closed, true, 'only the one that’s held');
    // What the browser closes by itself is there again.
    ref.element.fire('close');
    assert.equal(opened, 1);
    let kept = 0;
    ref.element.fire('keydown', { key: 'Escape', preventDefault() { kept++; } });
    assert.equal(kept, 1);
    ref.hold(false);
    ref.element.fire('keydown', { key: 'Escape', preventDefault() { kept++; } });
    ref.element.fire('close');
    assert.deepEqual([kept, opened], [1, 1]);
    leave();
    assert.equal(ref.element.closed, true);
    // Its own code closes it, held or not, and so does the end of the app.
    const [mine, last] = [manager.open('Mine', new FakeElement('p')), manager.open('Last', new FakeElement('p'))];
    mine.hold(true);
    mine.close();
    assert.equal(mine.element.closed, true);
    last.hold(true);
    manager.closeAll(true);
    assert.equal(last.element.closed, true);
});
/** The message box holding `value`, taller than it's shown. */
const box = value => Object.assign(new FakeElement('textarea'), { value, scrollHeight: 600, scrollTop: 0, selectionEnd: 0, setSelectionRange(start, end) { this.selectionEnd = end; }, focus() { document.activeElement = this; } });
test('given words to go on from, the message box has the keyboard at their end, in sight, and keeps it there when drawn again', () => {
    const input = box('A long quote');
    writeOn(input);
    assert.deepEqual([document.activeElement === input, input.selectionEnd, input.scrollTop], [true, 12, 600]);
    const root = { querySelector: () => input };
    input.scrollTop = 0;
    fitComposer(root);
    assert.equal(input.scrollTop, 600);
    input.scrollTop = 40;
    input.selectionEnd = 3;
    fitComposer(root);
    assert.equal(input.scrollTop, 40, 'the caret elsewhere, it stays');
    input.selectionEnd = 12;
    document.activeElement = null;
    fitComposer(root);
    assert.equal(input.scrollTop, 40, 'the keyboard elsewhere, it stays');
});
test('the app puts what it’s given in the message box so, and asks before a page with an unsaved note goes', () => {
    const controller = readFileSync('src/app/controller.ts', 'utf8');
    assert.match(controller, /prefillComposer = [^]*?this\.render\(\);\n[^\n]*#message-input'\);\n\s+if \(input\)\n\s+writeOn\(input\);\n/u);
    assert.match(controller, /beforeUnload = [^\n]*\n\s+if \([^\n]*\|\| hasUnsavedNotes\(this\)\) \{\n\s+event\.preventDefault\(\);/u);
});
