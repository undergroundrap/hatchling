import { codeKind } from './code-kind.js';
import { h } from './dom.js';
export interface MarkdownOptions {
    allowHeadings?: boolean;
    openArtifact?: (id: string) => void;
    /** How a run of text is shown, when not as itself: memory's text shows its hidden characters. */
    reveal?: (text: string) => Node;
    /**
     * What's shown under the bullet at `index`, counted through the text: memory's says where it came from.
     * With it, a bullet has its indented lines in it.
     */
    underBullet?: (index: number) => Node | null;
    /** How a fenced block is shown, when not as itself: an answer's has a frame of its own. `info` is all its line says after the fence, to be shown; its text is every byte between the fences. */
    codeBlock?: (info: string, text: string) => Node;
    /**
     * Whether `[label](target)` is a link, or an artifact's button. Unless it's asked for, it's the text it is: on a live
     * install the words may be the agent's. Only the demo's words, and Hatchling's own that are fixed, ask for it.
     */
    links?: boolean;
}
/** A fenced block: how its fence is written, and where it ends. */
interface Block {
    /** The mark of the list item that begins on the fence's line, or nothing. */
    readonly listMark: string;
    /** The column of the words of the item it's in: zero in none. */
    readonly item: number;
    /** The columns its fence is set in by, and whether a tab is some of that: with none, a tab in the block is the code's own. */
    readonly indent: number;
    readonly hasTab: boolean;
    /** The rest of the fence's line, as written: a language, more words, or nothing. */
    readonly info: string;
    /** The line after its last, and the one to go on from: past the fence that closes it, when one does. */
    readonly end: number;
    readonly next: number;
}
/** The column after `char` at `column`: a tab goes to the next multiple of four. */
const past = (column: number, char: string | undefined): number => char === '\t' ? column + 4 - column % 4 : column + 1;
/** The columns `start` takes, the start of a line. */
const columns = (start: string): number => [...start].reduce(past, 0);
const indentOf = (line: string): number => columns(/^[ \t]*/u.exec(line)?.[0] ?? '');
/** A line that begins a list item, up to its words. */
const ITEM = /^[ \t]*(?:[-*+•]|\d{1,9}[.)])[ \t]+/u;
/** A line with a fence on it: the space and the item's mark before it, the fence, and the rest. A ` after ones makes it code in a line. */
const FENCE = /^([ \t]*(?:([-*+•]|\d{1,9}[.)])[ \t]+)?)(`{3,}(?=[^`]*$)|~{3,})[ \t]*(.*)$/su;
/**
 * What may follow a ~~~: a language, and `,ignore`, `{1,3}` or `title="x"`. With any other word it's no fence: stricter
 * than CommonMark, as compilers underline with `~~~^~~~` and people write `~~~ Part 1 ~~~`.
 * A value without quotes takes no brace: with two ways to read one, a short line of them takes for ever.
 */
const AFTER_TILDES = /^[\p{L}\p{N}_+#.:/-]*(?:,[^\s{}`~^]*)?(?:[ \t]*\{[^{}`]*\}|[ \t]+[\w.:-]+=(?:"[^"`]*"|'[^'`]*'|[^\s"'`{}]+))*[ \t]*$/u;
/** A line of a block, without as much of the space at its start as its fence is set in by. A tab that goes on past that, or where the fence has none, is the code's. */
function setOut(line: string, { indent, hasTab }: Block): string {
    let at = 0;
    for (let column = 0; (line[at] === ' ' || (line[at] === '\t' && hasTab)) && past(column, line[at]) <= indent; at++)
        column = past(column, line[at]);
    return line.slice(at);
}
/** Only explicit http(s)/mailto links are navigable. HTML and embedded images are always plain text. */
export function safeLink(value: string): string | null {
    if (/[\u0000-\u0020\u007f]/u.test(value))
        return null;
    try {
        const url = new URL(value);
        return ['https:', 'http:', 'mailto:'].includes(url.protocol) ? url.href : null;
    }
    catch {
        return null;
    }
}
export function inlineText(text: string, options: MarkdownOptions = {}): DocumentFragment {
    const fragment = document.createDocumentFragment();
    const shown = (run: string): Node => options.reveal ? options.reveal(run) : document.createTextNode(run);
    const pattern = options.links === true
        ? /`[^`\n]+`|\*\*[^*\n]+\*\*|\*[^*\n]+\*|\[[^\]\n]+\]\([^\s)]+\)/gu
        : /`[^`\n]+`|\*\*[^*\n]+\*\*|\*[^*\n]+\*/gu;
    let offset = 0;
    for (const match of text.matchAll(pattern)) {
        const part = match[0];
        const index = match.index;
        fragment.append(shown(text.slice(offset, index)));
        if (part.startsWith('`'))
            fragment.append(h('code', {}, shown(part.slice(1, -1))));
        else if (part.startsWith('**'))
            fragment.append(h('strong', {}, shown(part.slice(2, -2))));
        else if (part.startsWith('*'))
            fragment.append(h('em', {}, shown(part.slice(1, -1))));
        else {
            const split = part.indexOf('](');
            const label = part.slice(1, split);
            const target = part.slice(split + 2, -1);
            if (target.startsWith('artifact:') && options.openArtifact) {
                const control = h('button', { class: 'markdown-artifact-link', type: 'button' }, shown(label));
                control.addEventListener('click', () => options.openArtifact?.(target.slice(9)));
                fragment.append(control);
            }
            else {
                const href = safeLink(target);
                fragment.append(href ? h('a', { href, target: '_blank', rel: 'noopener noreferrer' }, shown(label)) : shown(label));
            }
        }
        offset = index + part.length;
    }
    fragment.append(shown(text.slice(offset)));
    return fragment;
}
/**
 * Line-state parser keeps fenced commands intact across empty lines. No raw HTML, eval or DOM injection.
 * No line is ever left out: one that isn't what it looks like is shown as the text it is. Lists are drawn one deep:
 * an item set in under another is a line of text, so nothing the text says makes the page any deeper.
 */
export function markdown(text: string, allowHeadings = true, options: MarkdownOptions = {}): HTMLElement {
    const root = h('div', { class: 'markdown' });
    // As they are in the text, for a block of code; without a \r\n's \r, for all else.
    const written = text.split('\n');
    const lines = text.replaceAll('\r\n', '\n').split('\n');
    /** The fence each line may close, which is all it holds; or nothing. */
    const closing = lines.map(line => /^[ \t]*(`{3,}|~{3,})[ \t]*$/u.exec(line)?.[1] ?? '');
    /** The fences known to have nothing that closes them from here on. */
    const unclosed = new Set<string>();
    let index = 0;
    let bullets = 0;
    /** The column of the words of the list item we're under: zero under none. */
    let item = 0;
    /** Whether that item is a number at the start of a line. */
    let numbered = false;
    // JavaScript's whitespace takes in U+FEFF, which draws as nothing: a line or cell of it isn't blank, so it can be shown.
    const blank = (line: string): boolean => !line.replace(/[^\S\uFEFF]+/gu, '');
    const trimmed = (cell: string): string => {
        let end = cell.length;
        while (end > 0 && blank(cell[end - 1] ?? ''))
            end--;
        return cell.slice(0, end).replace(/^[^\S\uFEFF]+/u, '');
    };
    /** The item we're under after `line`: its own, or as much of the one before as it's still set in by. */
    const itemAfter = (line: string): number => {
        const own = ITEM.exec(line);
        if (own)
            numbered = /^\d/u.test(line);
        return own ? columns(own[0]) : Math.min(item, indentOf(line));
    };
    /**
     * The block whose fence is on the line `at`. In a list item it ends where it's closed, or where the item does: at a line
     * set in less than its words. In none it has to be closed, but for a ``` at the start of a line: an answer still being
     * written. Set in by four columns or more it's no fence, nor is a ~~~ set in at all outside a list.
     */
    const blockAt = (at: number): Block | null => {
        const [, start = '', listMark = '', fence = '', info = ''] = FENCE.exec(lines[at] ?? '') ?? [];
        const indent = columns(start);
        const inside = listMark === '' ? Math.min(item, indent) : indent;
        // Memory's own bullets keep all of their lines, and its lines are its text.
        if (fence === '' || (fence.startsWith('~') && !AFTER_TILDES.test(info)) || indent > inside + 3 || (indent > 0 && (options.underBullet || (inside === 0 && fence.startsWith('~')))))
            return null;
        const block = { listMark, item: inside, indent, hasTab: start.includes('\t'), info };
        const closes = (line: number): boolean => (closing[line] ?? '').startsWith(fence) && indentOf(lines[line] ?? '') < inside + 4;
        // Models write code that isn't set in as its item is, all of it or a line such as `EOF`. It ends at the next fence, if that closes it.
        const nextFence = (from: number): number => {
            let near = from;
            while (near < lines.length && !FENCE.test(lines[near] ?? ''))
                near++;
            return near;
        };
        // A fence with a word after it surely opens one. One without may be what's left over of a block in a block, with words after it.
        const opens = !blank(info);
        const underNumber = listMark === '' ? numbered : /^\d/u.test(lines[at] ?? '');
        /** Whether the list may go on at `line`: a bullet doesn't go on one of numbers. */
        const nextItem = (line: string): boolean => ITEM.test(line) && indentOf(line) < inside && (!opens || !underNumber || /^[ \t]*\d/u.test(line));
        /** The block up to `near`, set in by what all its lines are: any more is the code's. */
        const upTo = (near: number): Block => {
            const shared = lines.slice(at + 1, near).reduce((least, line) => blank(line) ? least : Math.min(least, indentOf(line)), indent);
            return { ...block, indent: shared, end: near, next: near + 1 };
        };
        let first = at + 1;
        while (first < lines.length && blank(lines[first] ?? ''))
            first++;
        if (indentOf(lines[first] ?? '') < inside && !nextItem(lines[first] ?? '')) {
            const near = nextFence(first);
            if (closes(near))
                return upTo(near);
        }
        for (let line = at + 1; line < lines.length && !(inside === 0 && unclosed.has(fence)); line++) {
            const said = lines[line] ?? '';
            if (closes(line))
                return { ...block, end: line, next: line + 1 };
            if (inside > 0 && !blank(said) && indentOf(said) < inside) {
                const near = nextFence(line);
                const codes = opens && closes(near) && indentOf(lines[near] ?? '') >= inside && !lines.slice(line, near).some(nextItem);
                return codes ? upTo(near) : { ...block, end: line, next: line };
            }
        }
        if (inside > 0 || (indent === 0 && fence.startsWith('`')))
            return { ...block, end: lines.length, next: lines.length };
        unclosed.add(fence);
        return null;
    };
    /** `block`, whose fence is at `index`: read past, and drawn. */
    const draw = (block: Block): Node => {
        const content = written.slice(index + 1, block.end).map(line => setOut(line, block)).join('\n');
        // The last line's end is the closing fence's.
        const code = block.end < lines.length ? content.replace(/\r$/u, '') : content;
        if (block.listMark !== '')
            numbered = /^\d/u.test(lines[index] ?? '');
        index = block.next;
        item = block.item;
        if (options.codeBlock)
            return options.codeBlock(block.info, code);
        const shown = code.replaceAll('\r\n', '\n');
        // A language that's known is said by the code itself; any other word on the fence's line is shown.
        const label = codeKind(block.info).name !== null || blank(block.info) ? null : h('span', { class: 'code-written' }, options.reveal ? options.reveal(block.info) : block.info);
        return h('pre', { 'data-language': block.info.trim() || 'text' }, label, h('code', {}, options.reveal ? options.reveal(shown) : shown));
    };
    /** A list as its first item's mark says: bullets, or numbers from the one that's written. */
    const listOf = (mark: string): HTMLElement => {
        const first = Number.parseInt(mark, 10);
        return Number.isNaN(first) ? h('ul') : h('ol', { start: first === 1 ? null : first });
    };
    const special = (at: number): boolean => /^(?:#{1,6} |[-*•] |\d{1,9}\. |> ?|\|)/u.test(lines[at] ?? '') || blockAt(at) !== null;
    while (index < lines.length) {
        const line = lines[index] ?? '';
        if (blank(line)) {
            index++;
            continue;
        }
        const isItem = /^(?:[-*•]|\d{1,9}\.) /u.test(line);
        const block = isItem ? null : blockAt(index);
        if (block) {
            const drawn = draw(block);
            if (block.listMark === '')
                root.append(drawn);
            else {
                const list = listOf(block.listMark);
                list.append(h('li', {}, drawn));
                root.append(list);
            }
            continue;
        }
        item = itemAfter(line);
        const heading = /^(#{1,6}) (.*)$/u.exec(line);
        if (heading) {
            const title = heading[2] ?? '';
            const level = heading[1]?.length ?? 1;
            const element = !allowHeadings ? h('p', {}, inlineText(title, options)) : level === 1 ? h('h1', {}, inlineText(title, options)) : level === 2 ? h('h2', {}, inlineText(title, options)) : h('h3', {}, inlineText(title, options));
            root.append(element);
            index++;
            continue;
        }
        if (/^\|.*\|$/u.test(line) && /^\|[\s:|-]+\|$/u.test(lines[index + 1] ?? '')) {
            const cells = (value: string): string[] => value.replace(/^\||\|$/gu, '').split('|').map(trimmed);
            // A cell at a time: a line can hold more of them than a call takes.
            const row = (value: string, scope: 'col' | null): HTMLElement => {
                const drawn = h('tr');
                for (const cell of cells(value))
                    drawn.append(h(scope ? 'th' : 'td', { scope }, inlineText(cell, options)));
                return drawn;
            };
            const table = h('table', {}, h('thead', {}, row(line, 'col')));
            const body = h('tbody');
            index += 2;
            while (index < lines.length && (lines[index] ?? '').startsWith('|')) {
                body.append(row(lines[index] ?? '', null));
                index++;
            }
            table.append(body);
            root.append(h('div', { class: 'markdown-table' }, table));
            continue;
        }
        if (isItem) {
            const ordered = /^\d/u.test(line);
            const list = listOf(line);
            while ((ordered ? /^\d{1,9}\. /u : /^[-*•] /u).test(lines[index] ?? '')) {
                const said = lines[index] ?? '';
                const drawn = h('li');
                const own = blockAt(index);
                if (own)
                    drawn.append(draw(own));
                else {
                    const words = [said.replace(/^(?:[-*•]|\d+\.) /u, '')];
                    item = itemAfter(said);
                    index++;
                    while (!ordered && options.underBullet && (lines[index] ?? '').startsWith('  ')) {
                        words.push((lines[index] ?? '').slice(2));
                        index++;
                    }
                    drawn.append(inlineText(words.join('\n'), options));
                    const under = ordered ? null : options.underBullet?.(bullets++);
                    if (under)
                        drawn.append(under);
                }
                // Blocks set in under it are the item's, and the list goes on after them.
                for (;;) {
                    let at = index;
                    while (at < lines.length && blank(lines[at] ?? ''))
                        at++;
                    const inside = blockAt(at);
                    if (inside === null || inside.item === 0 || inside.listMark !== '')
                        break;
                    index = at;
                    drawn.append(draw(inside));
                }
                list.append(drawn);
            }
            root.append(list);
            continue;
        }
        if (line.startsWith('>')) {
            const quote: string[] = [];
            while ((lines[index] ?? '').startsWith('>')) {
                quote.push((lines[index] ?? '').replace(/^> ?/u, ''));
                index++;
            }
            root.append(h('blockquote', {}, inlineText(quote.join('\n'), options)));
            continue;
        }
        const paragraph = [line];
        index++;
        while (index < lines.length && !blank(lines[index] ?? '') && !special(index)) {
            item = itemAfter(lines[index] ?? '');
            paragraph.push(lines[index] ?? '');
            index++;
        }
        root.append(h('p', {}, inlineText(paragraph.join('\n'), options)));
    }
    return root;
}
