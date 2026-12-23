import type { ChatBox, Words } from './chat-place.js';
/** What's known by a key in a chat: its messages, those not sent yet, and what was given in replies it doesn't show. */
const KEYS = ['data-message-id', 'data-outbox-id', 'data-chat-part'];
const keyOf = (row: Element): string | null => KEYS.map(key => row.getAttribute(key)).find(key => key !== null) ?? null;
/** Every run of text in `row`, with how many characters of it come before. */
function* texts(row: Element): Generator<{
    text: Node;
    before: number;
    length: number;
}> {
    const walk = document.createTreeWalker(row, NodeFilter.SHOW_TEXT);
    let before = 0;
    for (let text = walk.nextNode(); text; text = walk.nextNode()) {
        const length = text.textContent?.length ?? 0;
        yield { text, before, length };
        before += length;
    }
}
/** The first of `count` things in order for which `is` holds, or `count`. Halved, since each may have the page measured. */
function firstOf(count: number, is: (index: number) => boolean): number {
    let [from, to] = [0, count];
    while (from < to) {
        const middle = Math.floor((from + to) / 2);
        if (is(middle))
            to = middle;
        else
            from = middle + 1;
    }
    return from;
}
/** A chat's box in the page, and where its words are in it. */
export function chatBox(stream: HTMLElement): ChatBox {
    const rows = (): Element[] => [...stream.querySelector('.chat-column')?.children ?? []];
    const range = document.createRange();
    const measure = (text: Node, from: number, to: number): DOMRect => {
        range.setStart(text, from);
        range.setEnd(text, to);
        return range.getBoundingClientRect();
    };
    /** Where the character at `at` is, from the top of all there is to scroll: nowhere, when it isn't shown. */
    const place = (text: Node, at: number): number | null => {
        const { top, height } = measure(text, at, at + 1);
        return height > 0 ? top - stream.getBoundingClientRect().top + stream.scrollTop : null;
    };
    return {
        get scrollTop() { return stream.scrollTop; },
        set scrollTop(top) { stream.scrollTop = top; },
        get scrollHeight() { return stream.scrollHeight; },
        get clientHeight() { return stream.clientHeight; },
        get clientWidth() { return stream.clientWidth; },
        get hasEarlier() { return stream.querySelector('#chat-earlier') !== null; },
        get hasLater() { return stream.querySelector('#chat-later') !== null; },
        first() {
            const edge = stream.getBoundingClientRect().top;
            const all = rows();
            const cut = firstOf(all.length, index => (all[index]?.getBoundingClientRect().bottom ?? 0) > edge);
            for (const row of all.slice(cut)) {
                const message = keyOf(row);
                if (message === null)
                    continue;
                // A picture has no words: the next ones are held then.
                for (const { text, before, length } of texts(row)) {
                    if (length === 0 || measure(text, 0, length).bottom <= edge)
                        continue;
                    const at = firstOf(length - 1, index => measure(text, 0, index + 1).bottom > edge);
                    const top = place(text, at);
                    if (top !== null)
                        return { message, character: before + at, top };
                }
            }
            return null;
        },
        find(words: Words) {
            const row = rows().find(item => keyOf(item) === words.message);
            for (const { text, before, length } of row ? texts(row) : [])
                if (words.character < before + length)
                    return place(text, words.character - before);
            return null;
        },
        look(id: string) {
            const look = [...stream.querySelectorAll<HTMLElement>('[data-look]')].find(box => box.id === id)?.dataset['look'];
            return look === 'reading' || look === 'shown' ? look : null;
        },
    };
}
