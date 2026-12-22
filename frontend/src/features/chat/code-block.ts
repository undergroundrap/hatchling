// A block of code in the agent's answer (#521): in a frame of its own that
// scrolls sideways, with Copy, and Download through the Library's own save.
// Its words are the agent's: set as text, and saved only on the owner's
// click. The fence's language only picks from a list here, so it can't name
// the file or put words in the frame.
import type { AppContext } from '../../app/context.js';
import type { MarkdownOptions } from '../../components/markdown.js';
import type { DeepReadonly, Message } from '../../protocol/models.js';
import { h } from '../../components/dom.js';
import { button, markdown } from '../../components/ui.js';
import { copyWords } from './message-actions.js';
/** What a fence's language is called, by each name it goes by, and the ending its file is saved with. */
const LANGUAGES: readonly {
    readonly names: readonly string[];
    readonly label: string;
    readonly ending: string;
}[] = [
    { names: ['bash', 'sh', 'shell', 'zsh', 'console'], label: 'Shell', ending: 'sh' },
    { names: ['powershell', 'ps1', 'pwsh'], label: 'PowerShell', ending: 'ps1' },
    { names: ['c', 'h'], label: 'C', ending: 'c' },
    { names: ['cpp', 'c++', 'cc'], label: 'C++', ending: 'cpp' },
    { names: ['cs', 'csharp', 'c#'], label: 'C#', ending: 'cs' },
    { names: ['css'], label: 'CSS', ending: 'css' },
    { names: ['csv'], label: 'CSV', ending: 'csv' },
    { names: ['diff', 'patch'], label: 'Diff', ending: 'diff' },
    { names: ['fs', 'fsharp', 'f#'], label: 'F#', ending: 'fs' },
    { names: ['go', 'golang'], label: 'Go', ending: 'go' },
    { names: ['html'], label: 'HTML', ending: 'html' },
    { names: ['java'], label: 'Java', ending: 'java' },
    { names: ['js', 'javascript', 'mjs', 'jsx'], label: 'JavaScript', ending: 'js' },
    { names: ['json'], label: 'JSON', ending: 'json' },
    { names: ['kotlin', 'kt'], label: 'Kotlin', ending: 'kt' },
    { names: ['lua'], label: 'Lua', ending: 'lua' },
    { names: ['md', 'markdown'], label: 'Markdown', ending: 'md' },
    { names: ['php'], label: 'PHP', ending: 'php' },
    { names: ['py', 'python', 'python3'], label: 'Python', ending: 'py' },
    { names: ['r'], label: 'R', ending: 'r' },
    { names: ['rb', 'ruby'], label: 'Ruby', ending: 'rb' },
    { names: ['rs', 'rust'], label: 'Rust', ending: 'rs' },
    { names: ['sql'], label: 'SQL', ending: 'sql' },
    { names: ['swift'], label: 'Swift', ending: 'swift' },
    { names: ['toml'], label: 'TOML', ending: 'toml' },
    { names: ['ts', 'typescript', 'tsx'], label: 'TypeScript', ending: 'ts' },
    { names: ['xml', 'svg'], label: 'XML', ending: 'xml' },
    { names: ['yaml', 'yml'], label: 'YAML', ending: 'yaml' },
];
/** What the frame says a block is, and the name its file is saved by: text, for a language not in the list. */
export function codeKind(language: string): {
    readonly label: string;
    readonly file: string;
} {
    const { label, ending } = LANGUAGES.find(each => each.names.includes(language.toLowerCase())) ?? { label: 'Text', ending: 'txt' };
    return { label, file: `code.${ending}` };
}
/** One block, the `place`th of the message `messageId`: by which a redraw keeps the keyboard's place, and how far it's scrolled. */
export function codeBlock(ctx: AppContext, messageId: string, place: number, language: string, text: string): HTMLElement {
    const { label, file } = codeKind(language);
    const id = `code-${messageId}-${place}`;
    const port = ctx.agentFiles;
    const copy = button('Copy', () => copyWords(ctx, text, 'Copy code', 'Code to copy'), { variant: 'ghost', icon: 'copy', id: `${id}-copy` });
    copy.setAttribute('aria-label', 'Copy code');
    const download = port === undefined ? null : button('Download', () => {
        const saved = port.saveText(file, text);
        ctx.toast(saved.message, !saved.ok);
    }, { variant: 'ghost', icon: 'download', id: `${id}-download` });
    download?.setAttribute('aria-label', `Download code as ${file}`);
    return h('div', { class: 'code-block' }, h('div', { class: 'code-block-bar' }, h('span', { class: 'code-block-label' }, label), copy, download), h('div', { class: 'code-block-text', id: `${id}-text`, role: 'group', tabindex: 0, 'aria-label': `Code, ${label}`, 'data-scroll': `${id}-text` }, h('pre', {}, h('code', {}, text))));
}
/**
 * Words said in a chat, sent or not yet: the only way the chat draws any as Markdown. Connected to Hatchling they're the
 * agent's, or may quote it, so no part of them is a link: `[label](target)` is shown as it's written.
 */
export function chatWords(ctx: AppContext, text: string, options: Pick<MarkdownOptions, 'codeBlock'> = {}): HTMLElement {
    return markdown(text, false, { ...options, links: ctx.state.mode === 'scripted' });
}
/** A text message's words. Connected to Hatchling, each block of code in an answer has its frame. */
export function messageWords(ctx: AppContext, message: DeepReadonly<Extract<Message, {
    kind: 'text';
}>>): HTMLElement {
    if (ctx.state.mode !== 'live' || message.role !== 'agent')
        return chatWords(ctx, message.text);
    let place = 0;
    return chatWords(ctx, message.text, { codeBlock: (language, text) => codeBlock(ctx, message.id, place++, language, text) });
}
