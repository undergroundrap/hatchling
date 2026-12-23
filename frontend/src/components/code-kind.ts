// What a line that opens a block of code says of it. The words are the agent's:
// a language only picks from a list here, so it can't name the file.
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
    { names: ['text', 'txt', 'plaintext'], label: 'Text', ending: 'txt' },
    { names: ['toml'], label: 'TOML', ending: 'toml' },
    { names: ['ts', 'typescript', 'tsx'], label: 'TypeScript', ending: 'ts' },
    { names: ['xml', 'svg'], label: 'XML', ending: 'xml' },
    { names: ['yaml', 'yml'], label: 'YAML', ending: 'yaml' },
];
/**
 * What `info`, the rest of a fence's line, says: the name of the language it is, when it's one in the list and nothing
 * more; or null, and it's shown as it's written. The ending is by its first word: text, for one not in the list.
 */
export function codeKind(info: string): {
    readonly name: string | null;
    readonly file: string;
} {
    const [first = '', ...rest] = info.trim().split(/[\s,{]+/u);
    const known = LANGUAGES.find(each => each.names.includes(first.toLowerCase()));
    return { name: rest.length === 0 ? known?.label ?? null : null, file: `code.${known?.ending ?? 'txt'}` };
}
