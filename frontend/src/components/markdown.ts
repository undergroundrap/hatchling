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
    /** How a fenced block is shown, when not as itself: an answer's has a frame of its own. Its text is every byte between the fences. */
    codeBlock?: (language: string, text: string) => Node;
    /**
     * Whether `[label](target)` is a link, or an artifact's button. Unless it's asked for, it's the text it is: on a live
     * install the words may be the agent's. Only the demo's words, and Hatchling's own that are fixed, ask for it.
     */
    links?: boolean;
}
/** The line that opened a fenced block. */
interface Fence {
    /** The columns its block is set in by: under a list item, or past the marks of its own. */
    readonly indent: number;
    /** Whether a tab is some of that: with none, a tab in the block is the code's own. */
    readonly hasTab: boolean;
    /** The marks of the list items that begin on its line, the outermost first. */
    readonly items: readonly string[];
    readonly mark: string;
    /** The first word after the mark, as written: a language, or nothing. */
    readonly language: string;
}
/** A line that would close a fence of its mark. */
interface Close {
    readonly index: number;
    readonly mark: string;
    readonly indent: number;
}
/** Where a tab at `column` ends: at the next multiple of four. */
const tabStop = (column: number): number => column + 4 - column % 4;
/** The columns `start` takes, the start of a line. */
const columns = (start: string): number => [...start].reduce((column, char) => char === '\t' ? tabStop(column) : column + 1, 0);
const LIST_MARK = /[-*+•]|\d{1,9}[.)]/gu;
/**
 * The fence `line` may open, whatever is around it: three or more ` or ~, on a line of their own or as all a list item
 * begins with. No ` after ones: that's code in a line. And no ~ or ^ after a ~~~, which CommonMark allows: a compiler
 * underlines a mistake with `~~~~^~~~`, and `~~~ Part 1 ~~~` is a heading.
 */
function fenceOf(line: string): Fence | null {
    const [, start = '', mark = '', info = ''] = /^((?:[ \t]*(?:[-*+•]|\d{1,9}[.)])(?=[ \t]))*[ \t]*)(`{3,}|~{3,})(.*)$/su.exec(line) ?? [];
    if (mark === '' || (mark.startsWith('`') ? /`/u : /[~^]/u).test(info))
        return null;
    return { indent: columns(start), hasTab: start.includes('\t'), items: start.match(LIST_MARK) ?? [], mark, language: /^[^\s,{]*/u.exec(info.trim())?.[0] ?? '' };
}
/** The lines of `lines` that are a fence's mark with nothing after. */
function closesOf(lines: readonly string[]): Close[] {
    return lines.flatMap((line, index) => {
        const [, space = '', mark = ''] = /^([ \t]*)(`{3,}|~{3,})[ \t]*$/u.exec(line) ?? [];
        return mark === '' ? [] : [{ index, mark, indent: columns(space) }];
    });
}
/** A line of a block, without as much of the space at its start as its block is set in by. A tab that goes on past that, or where the fence has none, is the code's. */
function setOut(line: string, { indent, hasTab }: Fence): string {
    let at = 0;
    for (let column = 0; column < indent; at++) {
        if (line[at] === ' ')
            column++;
        else if (line[at] === '\t' && hasTab && tabStop(column) <= indent)
            column = tabStop(column);
        else
            break;
    }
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
/** What `line` says of what comes after it: that it's under a list item, or not, or as before. */
function isUnderItem(line: string, before: boolean): boolean {
    return before ? /^[ \t]|^(?:[-*+•]|\d{1,9}[.)])[ \t]/u.test(line) : /^ {0,3}(?:[-*+•]|\d{1,9}[.)])[ \t]/u.test(line);
}
/**
 * Line-state parser keeps fenced commands intact across empty lines. No raw HTML, eval or DOM injection.
 * No line is ever left out: one that isn't what it looks like is shown as the text it is.
 */
export function markdown(text: string, allowHeadings = true, options: MarkdownOptions = {}): HTMLElement {
    const root = h('div', { class: 'markdown' });
    // As they are in the text, for a block of code; without a \r\n's \r, for all else.
    const written = text.split('\n');
    const lines = text.replaceAll('\r\n', '\n').split('\n');
    const closes = closesOf(lines);
    /** The fences known to have nothing that closes them from here on, by mark and indent. */
    const unclosed = new Set<string>();
    /** The first of `closes` that isn't behind. */
    let ahead = 0;
    let index = 0;
    let bullets = 0;
    let underItem = false;
    // JavaScript's whitespace takes in U+FEFF, which draws as nothing: a line or cell of it isn't blank, so it can be shown.
    const blank = (line: string): boolean => !line.replace(/[^\S\uFEFF]+/gu, '');
    /** The line that closes `fence`, at `from` or after: at least as many of its mark, and not set in further than code would be. */
    const closeOf = (fence: Fence, from: number): number | null => {
        const key = `${fence.mark} ${fence.indent}`;
        if (unclosed.has(key))
            return null;
        while ((closes[ahead]?.index ?? index) < index)
            ahead++;
        for (let at = ahead; at < closes.length; at++) {
            const close = closes[at];
            if (close && close.index >= from && close.mark.startsWith(fence.mark) && close.indent < fence.indent + 4)
                return close.index;
        }
        unclosed.add(key);
        return null;
    };
    /**
     * The fence that opens at the line `at`, and where it ends. One at the start of its line, of `, goes on to the end when
     * nothing closes it. Any other has to be closed, or it would take in what isn't code; and one set in by four or
     * more columns is code only under a list item.
     */
    const fenceAt = (at: number): {
        readonly fence: Fence;
        readonly end: number;
    } | null => {
        const fence = fenceOf(lines[at] ?? '');
        // Memory's own bullets keep all of their lines, and its lines are its text.
        if (fence === null || (options.underBullet && fence.indent > 0) || (fence.items.length === 0 && fence.indent > 3 && !underItem))
            return null;
        const end = closeOf(fence, at + 1);
        return end !== null ? { fence, end } : fence.indent === 0 && fence.mark.startsWith('`') ? { fence, end: lines.length } : null;
    };
    /** The block `fence` opened at `index`, and ends at `end`: read past, and drawn. */
    const block = ({ fence, end }: {
        readonly fence: Fence;
        readonly end: number;
    }): Node => {
        const content = written.slice(index + 1, end).map(line => setOut(line, fence)).join('\n');
        // The last line's end is the closing fence's.
        const code = end < lines.length ? content.replace(/\r$/u, '') : content;
        index = end + 1;
        if (options.codeBlock)
            return options.codeBlock(fence.language, code);
        const shown = code.replaceAll('\r\n', '\n');
        return h('pre', { 'data-language': fence.language || 'text' }, h('code', {}, options.reveal ? options.reveal(shown) : shown));
    };
    /** A list as its first item's mark says: bullets, or numbers that go on from the one written. */
    const listOf = (mark: string): HTMLElement => {
        const first = Number.parseInt(mark, 10);
        return Number.isNaN(first) ? h('ul') : h('ol', { start: first === 1 ? null : first });
    };
    /** The items on the line of `fence` within the first of them, each in its own list, with `inside` in the last. */
    const nested = (fence: Fence, inside: Node): Node => fence.items.slice(1).reduceRight<Node>((within, mark) => {
        const list = listOf(mark);
        list.append(h('li', {}, within));
        return list;
    }, inside);
    const special = (at: number): boolean => /^(?:#{1,6} |[-*•] |\d{1,9}\. |> ?|\|)/u.test(lines[at] ?? '') || fenceAt(at) !== null;
    while (index < lines.length) {
        const line = lines[index] ?? '';
        if (blank(line)) {
            index++;
            continue;
        }
        const isItem = /^(?:[-*•]|\d{1,9}\.) /u.test(line);
        const opened = isItem ? null : fenceAt(index);
        if (opened) {
            const [mark] = opened.fence.items;
            const drawn = nested(opened.fence, block(opened));
            underItem = mark !== undefined || (underItem && opened.fence.indent > 0);
            if (mark === undefined)
                root.append(drawn);
            else {
                const list = listOf(mark);
                list.append(h('li', {}, drawn));
                root.append(list);
            }
            continue;
        }
        underItem = isUnderItem(line, underItem);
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
            const cells = (value: string): string[] => value.replace(/^\||\|$/gu, '').split('|').map((cell) => cell.replace(/^[^\S\uFEFF]+|[^\S\uFEFF]+$/gu, ''));
            const table = h('table', {}, h('thead', {}, h('tr', {}, ...cells(line).map((cell) => h('th', { scope: 'col' }, inlineText(cell, options))))));
            const body = h('tbody');
            index += 2;
            while (index < lines.length && (lines[index] ?? '').startsWith('|')) {
                body.append(h('tr', {}, ...cells(lines[index] ?? '').map((cell) => h('td', {}, inlineText(cell, options)))));
                index++;
            }
            table.append(body);
            root.append(h('div', { class: 'markdown-table' }, table));
            continue;
        }
        if (isItem) {
            const ordered = /^\d/u.test(line);
            const list = listOf(line);
            // Numbers go on by one; one that's written as another is that one, unless they're all written the same.
            let next = Number.parseInt(line, 10);
            let last = next;
            while (index < lines.length && (ordered ? /^\d{1,9}\. /u : /^[-*•] /u).test(lines[index] ?? '')) {
                const said = lines[index] ?? '';
                const number = ordered ? Number.parseInt(said, 10) : 0;
                const value = ordered && number !== next && number !== last ? number : null;
                next = (value ?? next) + 1;
                last = number;
                const item = h('li', { value });
                const own = fenceAt(index);
                if (own)
                    item.append(nested(own.fence, block(own)));
                else {
                    const words = [said.replace(/^([-*•]|\d+\.) /u, '')];
                    index++;
                    while (!ordered && options.underBullet && (lines[index] ?? '').startsWith('  ')) {
                        words.push((lines[index] ?? '').slice(2));
                        index++;
                    }
                    item.append(inlineText(words.join('\n'), options));
                    const under = ordered ? null : options.underBullet?.(bullets++);
                    if (under)
                        item.append(under);
                }
                // Blocks set in under it are the item's, and the list goes on after them.
                for (;;) {
                    let at = index;
                    while (at < lines.length && blank(lines[at] ?? ''))
                        at++;
                    const inside = /^[ \t]/u.test(lines[at] ?? '') ? fenceAt(at) : null;
                    if (inside === null || inside.fence.items.length > 0)
                        break;
                    index = at;
                    item.append(block(inside));
                }
                list.append(item);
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
            underItem = isUnderItem(lines[index] ?? '', underItem);
            paragraph.push(lines[index] ?? '');
            index++;
        }
        root.append(h('p', {}, inlineText(paragraph.join('\n'), options)));
    }
    return root;
}
