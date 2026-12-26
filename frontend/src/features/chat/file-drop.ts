// Files dropped on the chat, or pasted into it (#612). Dropped anywhere else
// in the app, a file would be opened by the browser in the app's place, and
// what was being written lost: that's stopped for the whole window.
/** Whether what's dragged holds files. */
function holdsFiles(event: DragEvent): boolean {
    return event.dataTransfer?.types.includes('Files') === true;
}
/** What was dropped or pasted: its files, and whether a folder was among them, which has nothing to send. */
interface Handed {
    readonly files: readonly File[];
    readonly hasFolder: boolean;
}
function handed(transfer: Pick<DataTransfer, 'items'>): Handed {
    const items = [...transfer.items].filter(item => item.kind === 'file');
    const isFolder = (item: DataTransferItem): boolean => item.webkitGetAsEntry()?.isDirectory === true;
    return { files: items.filter(item => !isFolder(item)).flatMap(item => item.getAsFile() ?? []), hasFolder: items.some(isFolder) };
}
/** Whether `words` only say what the files are called, or where they are, as copying a file does. */
function areNames(words: string, files: readonly File[]): boolean {
    const called = (line: string): readonly string[] => {
        const last = /^(?:file:|[a-z]:[\\/]|[\\/])/iu.test(line) ? line.split(/[\\/]/u).at(-1) ?? '' : line;
        try {
            return [last, decodeURIComponent(last)];
        }
        catch {
            return [last];
        }
    };
    return words.trim().split('\n').every(line => files.some(file => called(line.trim()).includes(file.name)));
}
/**
 * What was pasted: no files when it's words with a picture of them, as a word
 * processor and a spreadsheet copy, or no file at all. `hasWords`: there are
 * words of their own beside the files, to be put in the message too.
 */
export function pasted(data: Pick<DataTransfer, 'types' | 'items' | 'getData'> | null): Handed & {
    readonly hasWords: boolean;
} {
    const words = data?.getData('text/plain') ?? '';
    if (data === null || (words !== '' && (data.types.includes('text/html') || data.types.includes('text/rtf'))))
        return { files: [], hasFolder: false, hasWords: false };
    const { files, hasFolder } = handed(data);
    return { files, hasFolder, hasWords: words.trim() !== '' && !areNames(words, files) };
}
/** Has files dropped on or pasted into `view` go to `take`, with `words` over it while they're held above it. */
export function takeDrops(view: HTMLElement, words: string, take: ((files: readonly File[]) => void) | null, refuse: () => void): void {
    view.dataset['drop'] = words;
    const give = (files: readonly File[], hasFolder: boolean): void => {
        if (hasFolder || (take === null && files.length > 0))
            refuse();
        if (files.length > 0)
            take?.(files);
    };
    const over = (isOver: boolean): void => { view.classList.toggle('is-dropping', isOver); };
    view.addEventListener('dragover', event => {
        if (!holdsFiles(event) || event.dataTransfer === null)
            return;
        event.preventDefault();
        event.dataTransfer.dropEffect = 'copy';
        // Said again each time: the chat may be drawn anew under it.
        over(true);
    });
    view.addEventListener('dragleave', event => {
        if (!(event.relatedTarget instanceof Node) || !view.contains(event.relatedTarget))
            over(false);
    });
    view.addEventListener('drop', event => {
        over(false);
        if (!holdsFiles(event) || event.dataTransfer === null)
            return;
        event.preventDefault();
        const { files, hasFolder } = handed(event.dataTransfer);
        give(files, hasFolder);
    });
    view.addEventListener('paste', event => {
        const { files, hasFolder, hasWords } = pasted(event.clipboardData);
        if (files.length === 0 && !hasFolder)
            return;
        if (hasWords) {
            // The browser puts the words in first: taking the files draws the message box anew.
            setTimeout(() => give(files, hasFolder), 0);
            return;
        }
        event.preventDefault();
        give(files, hasFolder);
    });
}
/** Stops a file dropped where none is taken from being opened in the app's place. What this gives ends it. */
export function guardDrops(target: Window): () => void {
    const refuse = (event: DragEvent): void => {
        if (event.defaultPrevented || !holdsFiles(event) || event.dataTransfer === null)
            return;
        event.preventDefault();
        event.dataTransfer.dropEffect = 'none';
    };
    target.addEventListener('dragover', refuse);
    target.addEventListener('drop', refuse);
    return () => {
        target.removeEventListener('dragover', refuse);
        target.removeEventListener('drop', refuse);
    };
}
