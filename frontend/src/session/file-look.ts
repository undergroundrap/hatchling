// A look inside a file the agent gave (#521): which files have one, and what's
// shown of it. The bytes are the agent's: they're taken for text only when
// all of them are, and only the start is kept. Nothing here draws.
/** The most bytes a file the owner can look inside holds. All of it is read, to check it. */
export const LOOK_BYTES = 1024 * 1024;
/** The most lines, and characters, shown of one. */
export const LOOK_LINES = 40;
export const LOOK_CHARACTERS = 4000;
/** The endings of files that are plain text: a page or a drawing among them is shown as its source. */
const TEXT: ReadonlySet<string> = new Set([
    'md', 'markdown', 'rst', 'txt', 'text', 'log', 'csv', 'tsv', 'json', 'jsonl', 'yaml', 'yml', 'toml', 'ini', 'cfg', 'conf',
    'xml', 'html', 'htm', 'svg', 'css', 'scss', 'js', 'mjs', 'cjs', 'jsx', 'ts', 'tsx', 'py', 'rb', 'pl', 'php', 'rs', 'go',
    'java', 'kt', 'swift', 'c', 'h', 'cc', 'cpp', 'hpp', 'cs', 'lua', 'r', 'sql', 'sh', 'bash', 'zsh', 'fish', 'ps1', 'bat', 'cmd',
    'diff', 'patch', 'tex',
]);
/** Whether the owner can look inside a file, by its last ending and its size: not one of any other kind, and none too big. */
export function lookable(file: {
    readonly name: string;
    readonly bytes: number;
}): 'yes' | 'too_big' | 'no' {
    const dot = file.name.lastIndexOf('.');
    if (dot < 0 || !TEXT.has(file.name.slice(dot + 1).toLowerCase()))
        return 'no';
    return file.bytes <= LOOK_BYTES ? 'yes' : 'too_big';
}
/** Where the owner opens a look: each has its own, so one opened on a page opens nothing on the other. */
export type LookPage = 'chat' | 'library';
/** A look the owner opened: being read, failed, with nothing in it to show, or the file's start. */
export type Look = {
    readonly kind: 'reading';
} | {
    readonly kind: 'failed';
    readonly detail: string;
} | {
    readonly kind: 'nothing';
    readonly detail: string;
} | {
    readonly kind: 'shown';
    readonly text: string;
    /** Whether the file goes on after it. */
    readonly cut: boolean;
};
/** Something that's seen: not space, which U+FEFF is to JavaScript though it's shown by its code. */
const SEEN = /[\S\uFEFF]/u;
/** `bytes` as text, or none: UTF-8 to the last byte, and no NUL. */
function plainText(bytes: Uint8Array): string | null {
    if (bytes.includes(0))
        return null;
    try {
        // A U+FEFF at its start is kept, to be shown by its code as any hidden character is.
        return new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(bytes);
    }
    catch {
        return null;
    }
}
/** What's shown of the file `bytes`, once it's checked: its first lines, or why there's nothing to show. */
export function looked(bytes: Uint8Array): Look {
    if (bytes.length === 0)
        return { kind: 'nothing', detail: 'The file is empty.' };
    const text = plainText(bytes);
    if (text === null)
        return { kind: 'nothing', detail: 'It isn’t plain text, so there’s nothing to show. You can still download it.' };
    // Whole characters: twice as many units hold at least that many.
    const start = [...text.slice(0, LOOK_CHARACTERS * 2)].slice(0, LOOK_CHARACTERS).join('');
    const lines = start.split(/\r\n|\r|\n/u);
    // A line's end isn't another line.
    if (lines.at(-1) === '')
        lines.pop();
    const shown = lines.slice(0, LOOK_LINES).join('\n');
    const cut = start.length < text.length || lines.length > LOOK_LINES;
    // An empty box would say there's nothing in it, whatever comes after.
    if (!SEEN.test(shown))
        return { kind: 'nothing', detail: cut && SEEN.test(text) ? 'It starts with empty lines, so there’s nothing to see here. Download it to read the rest.' : 'There’s nothing to see in it but empty lines.' };
    return { kind: 'shown', text: shown, cut };
}
