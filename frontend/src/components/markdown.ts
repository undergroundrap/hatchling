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
    /** Whether `[label](target)` is a link, or an artifact's button. Off, it's the text it is: a live chat's words are the agent's. */
    links?: boolean;
}
/** The line that opened a fenced block. */
interface Fence {
    /** The columns it's set in by, under a list item. */
    readonly indent: number;
    readonly mark: string;
    /** The first word after the mark, as written: a language, or nothing. */
    readonly language: string;
}
/** A line's own space at its start, in columns: a tab is four. */
const columns = (space: string): number => space.replaceAll('\t', '    ').length;
/** The fence `line` opens; none for any other line. Three or more ` or ~, and no ` after ones: that's code in a line. */
function opensFence(line: string): Fence | null {
    const [, space = '', mark = '', info = ''] = /^([ \t]*)(`{3,}|~{3,})(.*)$/su.exec(line) ?? [];
    if (mark === '' || (mark.startsWith('`') && info.includes('`')))
        return null;
    return { indent: columns(space), mark, language: /^[^\s,{]*/u.exec(info.trim())?.[0] ?? '' };
}
/** Whether `line` closes `fence`: at least as many of the same mark with nothing after, and not set in further than code would be. */
function closesFence(line: string, fence: Fence): boolean {
    const [, space = '', mark = ''] = /^([ \t]*)(`{3,}|~{3,})[ \t]*$/u.exec(line) ?? [];
    return mark.startsWith(fence.mark) && columns(space) < fence.indent + 4;
}
/** A line of a block, without as much of the space at its start as its fence is set in by. */
function setOut(line: string, indent: number): string {
    let at = 0;
    for (let gone = 0; gone < indent && (line[at] === ' ' || line[at] === '\t'); at++)
        gone += columns(line[at] ?? '');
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
    const pattern = options.links === false
        ? /`[^`\n]+`|\*\*[^*\n]+\*\*|\*[^*\n]+\*/gu
        : /`[^`\n]+`|\*\*[^*\n]+\*\*|\*[^*\n]+\*|\[[^\]\n]+\]\([^\s)]+\)/gu;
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
/** Line-state parser keeps fenced commands intact across empty lines. No raw HTML, eval or DOM injection. */
export function markdown(text: string, allowHeadings = true, options: MarkdownOptions = {}): HTMLElement {
    const root = h('div', { class: 'markdown' });
    // As they are in the text, for a block of code; without a \r\n's \r, for all else.
    const written = text.split('\n');
    const lines = text.replaceAll('\r\n', '\n').split('\n');
    let index = 0;
    let bullets = 0;
    // JavaScript's whitespace takes in U+FEFF, which draws as nothing: a line or cell of it isn't blank, so it can be shown.
    const blank = (line: string): boolean => !line.replace(/[^\S\uFEFF]+/gu, '');
    const special = (line: string): boolean => opensFence(line) !== null || /^(?:#{1,6} |[-*•] |\d+\. |> ?|\|)/u.test(line);
    while (index < lines.length) {
        const line = lines[index] ?? '';
        if (blank(line)) {
            index++;
            continue;
        }
        const fence = opensFence(line);
        if (fence) {
            const content: string[] = [];
            index++;
            while (index < lines.length && !closesFence(lines[index] ?? '', fence)) {
                content.push(setOut(written[index] ?? '', fence.indent));
                index++;
            }
            const isClosed = index < lines.length;
            index++;
            // The last line's end is the closing fence's.
            const code = isClosed ? content.join('\n').replace(/\r$/u, '') : content.join('\n');
            if (options.codeBlock) {
                root.append(options.codeBlock(fence.language, code));
                continue;
            }
            const shown = code.replaceAll('\r\n', '\n');
            root.append(h('pre', { 'data-language': fence.language || 'text' }, h('code', {}, options.reveal ? options.reveal(shown) : shown)));
            continue;
        }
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
        if (/^[-*•] |^\d+\. /u.test(line)) {
            const ordered = /^\d+\. /u.test(line);
            const list = ordered ? h('ol') : h('ul');
            while (index < lines.length && (ordered ? /^\d+\. /u : /^[-*•] /u).test(lines[index] ?? '')) {
                const said = [(lines[index] ?? '').replace(/^([-*•]|\d+\.) /u, '')];
                index++;
                while (!ordered && options.underBullet && (lines[index] ?? '').startsWith('  ')) {
                    said.push((lines[index] ?? '').slice(2));
                    index++;
                }
                list.append(h('li', {}, inlineText(said.join('\n'), options), ordered ? null : options.underBullet?.(bullets++)));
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
        while (index < lines.length && !blank(lines[index] ?? '') && !special(lines[index] ?? '')) {
            paragraph.push(lines[index] ?? '');
            index++;
        }
        root.append(h('p', {}, inlineText(paragraph.join('\n'), options)));
    }
    return root;
}
