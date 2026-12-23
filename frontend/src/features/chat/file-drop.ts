// Files dropped on the chat, or pasted into it (#612). Dropped anywhere else
// in the app, a file would be opened by the browser in the app's place, and
// what was being written lost: that's stopped for the whole window.
/** Whether what's dragged holds files. */
function holdsFiles(event: DragEvent): boolean {
    return event.dataTransfer?.types.includes('Files') === true;
}
/** The files dropped, and whether a folder was among them: one has nothing to send. */
function dropped(transfer: DataTransfer): {
    readonly files: readonly File[];
    readonly hasFolder: boolean;
} {
    const items = [...transfer.items].filter(item => item.kind === 'file');
    const isFolder = (item: DataTransferItem): boolean => item.webkitGetAsEntry()?.isDirectory === true;
    return { files: items.filter(item => !isFolder(item)).flatMap(item => item.getAsFile() ?? []), hasFolder: items.some(isFolder) };
}
/**
 * The files pasted: none when what was copied is words with a picture of
 * them, as a word processor and a spreadsheet copy, or no file at all.
 */
export function pasted(data: Pick<DataTransfer, 'types' | 'files' | 'getData'> | null): readonly File[] {
    if (data === null)
        return [];
    const isWords = data.getData('text/plain') !== '' && (data.types.includes('text/html') || data.types.includes('text/rtf'));
    return isWords ? [] : [...data.files];
}
/** Has files dropped on or pasted into `view` go to `take`, with `words` over it while they're held above it. */
export function takeDrops(view: HTMLElement, words: string, take: (files: readonly File[]) => void, folder: () => void): void {
    view.dataset['drop'] = words;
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
        const { files, hasFolder } = dropped(event.dataTransfer);
        if (hasFolder)
            folder();
        if (files.length > 0)
            take(files);
    });
    view.addEventListener('paste', event => {
        const files = pasted(event.clipboardData);
        if (files.length === 0)
            return;
        event.preventDefault();
        take(files);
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
