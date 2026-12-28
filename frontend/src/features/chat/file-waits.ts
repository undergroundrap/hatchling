// A file the owner gave that holds a secret, or couldn't be checked for one,
// and waits for their yes (#1525). Hatchling keeps it apart from the agent's
// inbox, where no run can reach it, so what's said of it says that first, then
// what a yes and a no each do. Where it isn't known what came of an answer,
// that's what is said, with nothing to press. The chat, the note above its message box and
// the Library all ask in these words, with these answers. The owner's name for
// a file is untrusted text: shown only inert.
import type { AppContext } from '../../app/context.js';
import type { CommandResult } from '../../protocol/models.js';
import type { InboxPort, WaitingFile } from '../../session/inbox.js';
import { h } from '../../components/dom.js';
import { onlyWhenMeant } from '../../components/settled.js';
import { button } from '../../components/ui.js';
import { clock, dayWords } from '../../presentation/format.js';
import { revealedText, revealedValue } from '../approvals/fields.js';
import { sizeWords } from '../../session/inbox.js';
import { glyph } from './file-out.js';
import { extensionLabel } from './message-actions.js';
/** What's said of a file that waits, before anything else. */
const WAITS = 'Waiting for your yes. The agent can’t reach it until then.';
/** Why files wait, and what each answer does. */
export function waitingWhy(count: number): string {
    const [it, holds, copy] = count === 1 ? ['it', 'It has one of your saved secrets in it', 'copy'] : ['them', 'Each has one of your saved secrets in it', 'copies'];
    return `${holds}, or couldn’t be checked. Yes puts ${it} in the agent’s inbox, where the agent may read ${it}, and with a hosted model, so may the model’s provider. No deletes Hatchling’s ${copy}; your own ${count === 1 ? 'file stays as it is' : 'files stay as they are'}. With no answer, ${count === 1 ? 'it’s' : 'they’re'} kept for at least seven days.`;
}
/** What's said while the owner's answer is on its way. */
function answeringWords(give: boolean): string {
    return give ? 'Giving it to the agent…' : 'Deleting Hatchling’s copy…';
}
/** When `file` was given, inside a sentence. */
function givenAt(file: WaitingFile): string {
    const at = new Date(file.since * 1000);
    return `given ${dayWords(at, new Date())} at ${clock(at)}`;
}
/** What tells `file` from the others that wait by the same name, after that name: when it was given, and its place where that's the same too. Nothing where no other has it. */
export function apart(port: InboxPort, file: WaitingFile): string {
    const same = port.waiting().filter(other => other.name === file.name);
    if (!same.some(other => other.id !== file.id))
        return '';
    const then = same.filter(other => givenAt(other) === givenAt(file));
    const place = then.findIndex(other => other.id === file.id) + 1;
    return ` (${givenAt(file)}${place > 0 && then.length > 1 ? `, ${place} of ${then.length}` : ''})`;
}
/** The owner's name for `file`, inert, told from others that wait by the same name. */
function namedApart(port: InboxPort, file: WaitingFile): string {
    return `${revealedText(file.name)}${apart(port, file)}`;
}
/** What the owner is told came of their answer for `files`: with several, each that didn't go as asked by its name. */
function answeredWords(names: readonly string[], results: readonly CommandResult[]): string {
    const failed = results.flatMap((result, at) => result.ok ? [] : [`${names[at] ?? ''}: ${result.message}`]);
    const count = results.length - failed.length;
    return [...failed, ...(count === 0 ? [] : [failed.length === 0 ? 'They’re in the agent’s inbox now.' : count === 1 ? 'The other is in the agent’s inbox now.' : 'The others are in the agent’s inbox now.'])].join(' ');
}
/** What's said where Hatchling hasn't said what came of the owner's answer, or whether the file waits still. */
const UNSURE: ReadonlyMap<boolean | null, string> = new Map([
    [true, 'You said yes, and Hatchling hasn’t said yet whether the agent got it.'],
    [false, 'You said no, and Hatchling hasn’t said yet whether its copy is deleted.'],
    [null, 'Hatchling hasn’t said yet whether it still waits for you.'],
]);
/** Says the owner's answer for `files`, and what came of it once. */
function answer(ctx: AppContext, port: InboxPort, files: readonly WaitingFile[], give: boolean): void {
    const names = files.map(file => namedApart(port, file));
    // With no message that waits for it, the agent hears of it as of any file given without one.
    const isAlone = give && !ctx.tray?.awaiting(ctx.tray.chatId ?? '').some(file => files.some(each => each.id === file.id));
    void Promise.all(files.map(file => port.answer(file.id, give))).then(results => {
        const [only] = results;
        if (only !== undefined)
            ctx.toast(results.length > 1 ? answeredWords(names, results) : `${only.message}${only.ok && isAlone ? ' The agent is told of it when it next starts on a message of yours.' : ''}`, results.some(result => !result.ok));
    });
    ctx.render();
}
/** The owner's answers for the `files` that wait, asked in `where`: one yes for all of them, and a no for each; with `more` presses that answer nothing. */
export function waitingAnswers(ctx: AppContext, port: InboxPort, files: readonly WaitingFile[], where: string, more: readonly HTMLElement[] = []): HTMLElement {
    const [only] = files;
    const press = (label: string, about: readonly WaitingFile[], id: string, act: () => void): HTMLElement => {
        const node = button(label, act, { variant: 'link', id: `${id}-in-${where}` });
        // Read out by itself, a button says which file it's for, where its words don't: those come first, as they're seen.
        if (about.length > 0)
            node.setAttribute('aria-label', `${label}: ${about.map(file => namedApart(port, file)).join('; ')}`);
        // Not on to another file's answer: the same key once more would give it.
        node.dataset['focusNext'] = where === 'chat' ? 'composer main' : 'main';
        return node;
    };
    const row = h('div', { class: 'file-answers' }, press(files.length === 1 ? 'Give it to the agent' : 'Give them to the agent', files, files.length === 1 && only !== undefined ? `give-${only.id}` : 'give-all', () => answer(ctx, port, files, true)), ...files.map((file, at) => press(files.length === 1 ? 'Don’t give it' : `Don’t give ${namedApart(port, file)}`, files.length === 1 ? [file] : [], `dont-give-${file.id}`, () => answer(ctx, port, files.slice(at, at + 1), false))), ...more);
    onlyWhenMeant(row, `files ${files.map(file => file.id).join(' ')} in ${where}`);
    return row;
}
/** A file that waits, or did and isn't in, as a card: its name and size, what's said of it, and its answers while it waits. With `why`, what they do is said on it. */
export function waitingCard(ctx: AppContext, port: InboxPort, file: WaitingFile, where: string, why: boolean): HTMLElement {
    const type = extensionLabel(file.name);
    const said = (...words: (string | Node)[]): HTMLElement => h('p', { class: 'given-file-detail' }, ...words);
    const look = (): HTMLElement => button('Look in its inbox', () => ctx.navigate('library', 'inbox'), { variant: 'link' });
    const card = h('article', { class: 'given-card given-in', id: `waiting-${file.id}-in-${where}`, tabindex: -1, 'aria-label': `${namedApart(port, file)}${file.state === 'waits' ? ', waiting for your yes' : ''}` }, h('div', { class: 'native-file-card attachment-card' }, h('div', { class: 'native-file-open' }, glyph(file.name), h('div', { class: 'row-copy' }, h('strong', {}, revealedValue(file.name)), h('span', { class: 'native-file-type' }, `${type === undefined ? '' : `${type} · `}${sizeWords(file.bytes)} · ${givenAt(file)}`)))));
    switch (file.state) {
        case 'waits':
            if (file.answering !== null)
                card.append(said(answeringWords(file.answering)));
            else
                card.append(said(`${WAITS}${why ? ` ${waitingWhy(1)}` : ''}`), waitingAnswers(ctx, port, [file], where));
            break;
        case 'unsure':
            card.append(said(UNSURE.get(file.answered) ?? ''));
            break;
        case 'given':
            card.append(said(file.removed ? 'It went into the agent’s inbox. ' : 'It’s in the agent’s inbox. ', look()));
            break;
        case 'let_go':
            card.append(said('Not given to the agent. Hatchling’s copy is deleted.'));
            break;
        case 'unconfirmed':
            card.append(said('You said yes, and it isn’t known whether the agent got it. ', look()));
            break;
        case 'over':
            card.append(said('It no longer waits for you, and what became of it isn’t known here. ', look()));
    }
    return card;
}
/** What's said above the message box while a message waits for the owner's yes to `files`, after their names. */
export function yesWords(files: readonly WaitingFile[]): string {
    return `${files.length === 1 ? 'waits' : 'wait'} for your yes, and so does your message. The agent can’t reach ${files.length === 1 ? 'it' : 'them'} until then. ${waitingWhy(files.length)}`;
}
/** The files that wait for the owner's answer, but for those the message in its box asks about. */
export function otherWaiting(ctx: Pick<AppContext, 'inbox' | 'tray'>): readonly WaitingFile[] {
    const asked = new Set(ctx.tray?.awaiting(ctx.tray.chatId ?? '').map(file => file.id));
    return ctx.inbox?.waiting().filter(file => file.answering === null && !asked.has(file.id)) ?? [];
}
/** The title of a file that waits, where the owner is told what needs them. */
export const WAITING_TITLE = 'A file waits for your yes';
/** What's said of it there: with the owner's name for it, untrusted text. */
export function waitingDetail(ctx: Pick<AppContext, 'inbox'>, file: WaitingFile): string {
    return `${file.name}${ctx.inbox === undefined ? '' : apart(ctx.inbox, file)}: the agent can’t reach it until you say yes. ${waitingWhy(1)}`;
}
