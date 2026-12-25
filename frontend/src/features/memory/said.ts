// "What you've said" on the Memory page (WO-081): what the owner wrote in
// earlier conversations, kept sealed so the agent can find it. A list by day,
// a search, one deleted or all, a file of all of it, and the switch. The page
// says what it read and no more: a list it couldn't read is never "none", and
// a deletion Hatchling didn't answer is never said to be done.
import type { AppContext } from '../../app/context.js';
import { h } from '../../components/dom.js';
import { icon } from '../../components/icons.js';
import { button, emptyState, toggle } from '../../components/ui.js';
import type { SaidAlike, SaidFound, SaidKeeping, SaidMessage, SaidPort } from '../../session/said.js';
import { messagesOf, sentIn } from '../../session/said.js';
import { revealedText, revealedValue } from '../approvals/fields.js';
import { homeChat } from '../chat/side-chats.js';
import { isConnected, listStanding } from '../connection/standing.js';
/** The section's heading, for what leads to it and for the keyboard once a message is gone. */
export const SAID_ID = 'memory-said';
const FIND_ID = 'memory-said-find';
/** How long the owner stops typing before what they wrote is looked for: each search reads all that's kept. */
const PAUSE_MS = 250;
/** How much of a message is shown before it's opened, in characters, and how much of that comes before the words looked for. */
const SHORT = 420, BEFORE = 120;
/** What deleting can't take back, said wherever the owner deletes. */
const NOT_TAKEN_BACK = 'It can’t take back what the model already read in the conversation that’s open, or what’s in an older backup.';
/** The messages opened whole, by their ids, till the page is left. */
const opened = new Set<string>();
/** The delete that's on its way: a second press sends no second one. */
const deleting = new Set<string>();
let typing: ReturnType<typeof setTimeout> | undefined;
/** `at` moved off the middle of a character of two. */
function whole(words: string, at: number): number {
    const code = words.charCodeAt(at);
    return code >= 0xDC00 && code <= 0xDFFF ? at + 1 : at;
}
/** The part of `words` that's shown at first: its start, or, looking for something further in, what's around it. The whole of a short one. */
export function shortOf(words: string, find: string): string {
    if (words.length <= SHORT)
        return words;
    const lower = words.toLowerCase();
    const places = find.toLowerCase().split(/\s+/u).filter(word => word !== '').map(word => lower.indexOf(word)).filter(at => at >= 0);
    const at = places.length === 0 ? 0 : Math.min(...places);
    const from = at < SHORT - BEFORE ? 0 : whole(words, at - BEFORE);
    const to = whole(words, Math.min(words.length, from + SHORT));
    return `${from === 0 ? '' : '…'}${words.slice(from, to)}${to >= words.length ? '' : '…'}`;
}
/** What a message is called to who hears the page: its start, in one line. */
function nameOf(message: SaidMessage): string {
    const line = revealedText(message.words).replace(/\s+/gu, ' ').trim();
    return line.length <= 60 ? line : `${line.slice(0, whole(line, 60)).trimEnd()}…`;
}
/** What's said when a search ends, to who hears the page: the page is drawn anew each time, and a region that comes with its words isn't read out. */
const heard = new WeakMap<AppContext, {
    readonly node: HTMLElement;
    words: string;
}>();
function hear(ctx: AppContext, words: string): HTMLElement {
    const last = heard.get(ctx) ?? { node: h('p', { class: 'sr-only', role: 'status', 'aria-live': 'polite' }), words: '' };
    heard.set(ctx, last);
    if (last.words !== words) {
        last.words = words;
        setTimeout(() => { last.node.textContent = last.words; }, 100);
    }
    return last.node;
}
/** How many there are, since when, and what isn't there, in a few short sentences. `isHere`: on the page that lists them, which can delete those that can't be listed. */
export function keepingSaid(keeping: SaidKeeping, isHere = true): string {
    const { count, since, isFull, isSomeUnread } = keeping;
    return [
        count === null || count === 0 ? '' : since === null ? `${messagesOf(count)}.` : `${messagesOf(count)}, from ${since} on.`,
        isFull ? 'There was no more room, so the oldest were deleted.' : '',
        isSomeUnread ? isHere ? 'Some may still be here that can’t be listed. “Delete everything” deletes those too.' : 'Some may be there that can’t be listed.' : '',
    ].filter(words => words !== '').join(' ');
}
/** What a search found, in words. */
function foundSaid(found: SaidFound): string {
    return found.count === 0 ? 'None of your messages has these words.' : found.count === 1 ? '1 message has these words.' : `${found.count} messages have these words.`;
}
/** What stayed when the owner last forgot a memory, though it mentions it or a part of it: how many, and those Hatchling named, to look at and delete. */
function alikeNote(ctx: AppContext, port: SaidPort, { count, messages }: SaidAlike): HTMLElement {
    const rest = count - messages.length;
    const where = rest === 0 ? '' : messages.length === 0 ? ` Search for ${count === 1 ? 'it' : 'them'} below.` : ` The newest ${messages.length === 1 ? 'one is' : `${messages.length} are`} here: search for the ${rest === 1 ? 'other' : 'others'} below.`;
    const words = `${messagesOf(count)} that ${count === 1 ? 'mentions' : 'mention'} what you just forgot, or a part of it, ${count === 1 ? 'is' : 'are'} still kept.${where}`;
    return h('section', { class: 'settings-group said-alike', 'aria-label': 'Still kept', 'data-motion': 'said-alike' }, h('p', {}, words), messages.length === 0 ? null : h('ul', { class: 'said-list' }, ...messages.map((message, at) => row(ctx, port, message, '', messages[at + 1] ?? messages[at - 1], 'alike-'))));
}
/** One message: when, its words, and the way to delete it. The keyboard goes on to `next`'s button, or the heading when there's none. `where` tells its ids from those of the same message in the list. */
function row(ctx: AppContext, port: SaidPort, message: SaidMessage, find: string, next: SaidMessage | undefined, where = ''): HTMLElement {
    const forgetId = (id: string): string => `said-forget-${where}${id}`;
    const isOpen = opened.has(message.id);
    const short = shortOf(message.words, find);
    const forget = (): void => {
        if (deleting.has(message.id))
            return;
        deleting.add(message.id);
        ctx.render();
        void port.forget(message.id).then(result => { ctx.toast(result.message, !result.ok); }).finally(() => { deleting.delete(message.id); ctx.render(); });
    };
    const remove = button('Delete', () => ctx.dialogs.confirm('Delete this message?', `It’s deleted for good, and the agent can’t find it again. ${NOT_TAKEN_BACK}`, forget, { label: 'Delete', danger: true, detail: h('blockquote', { class: 'said-quote' }, revealedValue(short)) }), { variant: 'ghost', id: forgetId(message.id) });
    remove.setAttribute('aria-disabled', String(deleting.has(message.id)));
    remove.setAttribute('aria-label', `Delete: ${nameOf(message)}`);
    remove.setAttribute('data-focus-next', next ? `${forgetId(next.id)} ${SAID_ID}` : SAID_ID);
    const more = short === message.words ? null : button(isOpen ? 'Show less' : 'Show all of it', () => {
        if (!opened.delete(message.id))
            opened.add(message.id);
        ctx.render();
    }, { variant: 'link', id: `said-more-${where}${message.id}` });
    more?.setAttribute('aria-expanded', String(isOpen));
    const chat = sentIn(ctx.state.chats, message.chatId);
    const about = [message.day, `${chat.slice(0, 1).toUpperCase()}${chat.slice(1)}`, message.isPasted ? 'Pasted, so perhaps someone else’s words' : '', message.isCut ? 'Only its start and end are kept' : ''].filter(words => words !== '').join(' · ');
    return h('li', { class: 'said-message', 'data-motion': `said-${where}${message.id}` }, h('div', { class: 'said-words' }, h('p', { class: 'tiny muted' }, about), h('p', {}, revealedValue(isOpen ? message.words : short)), more), remove);
}
/** The field that looks for words. What's typed is looked for once the owner pauses. */
function search(ctx: AppContext, port: SaidPort): HTMLElement {
    const field = h('input', { type: 'search', id: FIND_ID, placeholder: 'Search', 'aria-label': 'Search what you’ve said', autocomplete: 'off', value: ctx.ui.saidFind });
    const typed = (): void => {
        ctx.ui.saidFind = field.value;
        clearTimeout(typing);
        typing = setTimeout(() => { void port.find(ctx.ui.saidFind); }, PAUSE_MS);
    };
    // A word still being put together would be lost with the page drawn anew.
    field.addEventListener('input', (event) => {
        if (!('isComposing' in event && event.isComposing === true))
            typed();
    });
    field.addEventListener('compositionend', typed);
    return h('label', { class: 'library-search said-search' }, icon('search', 16), field);
}
/** The switch. Off deletes what there is, so it's asked first, and Cancel leaves it on. */
function keepToggle(ctx: AppContext, port: SaidPort, isOn: boolean): HTMLElement {
    const set = (on: boolean): void => {
        void port.keep(on).then(result => {
            if (result.ok && !on)
                ctx.ui.saidFind = '';
            ctx.toast(result.message, !result.ok);
            ctx.render();
        });
    };
    return h('div', { class: 'settings-group' }, toggle('Keep what you write', isOn, (on) => {
        if (on)
            set(true);
        else
            ctx.dialogs.confirm('Stop keeping what you write?', `Everything you’ve said is deleted for good, and what you write from now on isn’t kept for later. ${NOT_TAKEN_BACK}`, () => set(false), { label: 'Turn off and delete', danger: true, cancelled: () => ctx.render() });
    }, 'So the agent can find it in later conversations. Off, everything listed here is deleted.'));
}
/** All of it: into a file, or gone. */
function whatever(ctx: AppContext, port: SaidPort, count: number | null): HTMLElement {
    const forgetAll = (): void => {
        void port.forgetAll().then(result => {
            if (result.ok)
                ctx.ui.saidFind = '';
            ctx.toast(result.message, !result.ok);
            ctx.render();
        });
    };
    const isBusy = port.isDownloading();
    const download = button(isBusy ? 'Getting it ready…' : 'Download', () => {
        void port.download().then(result => {
            if (result.message !== '')
                ctx.toast(result.message, !result.ok);
        });
    }, { variant: 'secondary', icon: 'download', id: 'said-download' });
    download.setAttribute('aria-disabled', String(isBusy));
    const all = button('Delete everything', () => ctx.dialogs.confirm('Delete everything you’ve said?', `All of your messages kept here are deleted for good, not only those you see now. ${NOT_TAKEN_BACK}`, forgetAll, { label: 'Delete everything', danger: true }), { variant: 'danger', id: 'said-forget-all' });
    all.setAttribute('data-focus-next', SAID_ID);
    return h('div', { class: 'action-row said-all' }, count === 0 ? null : download, all);
}
/** Puts what the owner has said on the page. Nothing in the demo, which keeps none. */
export function appendSaid(ctx: AppContext, page: HTMLElement): void {
    const port = ctx.whatYouSaid;
    if (!port)
        return;
    const section = h('section', { class: 'memory-said', 'aria-labelledby': SAID_ID }, h('h2', { class: 'idea-section-title', id: SAID_ID, tabindex: -1, 'data-motion': 'head-said' }, 'What you’ve said'), h('p', { class: 'muted' }, `Your own messages from ${homeChat(ctx) === 'the chat' ? 'the chat' : 'your chats'}, kept on this computer, encrypted. The agent’s answers and what’s in your files aren’t here. A password you typed can be, unless it was saved in Hatchling before: if you see one, delete it.`));
    page.append(section);
    const listed = port.listed(), keeping = port.keeping(), found = port.found();
    if (listed === 'off') {
        section.append(emptyState('memory', 'Hatchling keeps nothing you’ve said on this install.', 'How it’s set up turns off what that needs.'));
        return;
    }
    // Not connected, the top of the page says so, and what's here is what was last read.
    const standing = isConnected(ctx) ? listStanding(ctx, { name: 'messages', listed, shown: keeping !== null, kind: 'ideas', again: () => port.retry().then(() => port.listed() === 'read'), id: 'said-retry', title: 'What you’ve said couldn’t be read', detail: keeping === null ? port.detail() : `${port.detail()} This is what was last read.` }) : null;
    if (standing)
        section.append(standing);
    if (keeping === null || found === null)
        return;
    section.append(keepToggle(ctx, port, keeping.isOn));
    const alike = port.alike();
    if (alike !== null)
        section.append(alikeNote(ctx, port, alike));
    const isNone = keeping.count === 0;
    const about = keepingSaid(keeping);
    if (about !== '')
        section.append(h('p', { class: 'muted said-about' }, about));
    if (isNone) {
        // What can't be read, or a deletion couldn't take, is there though none is listed: it's said above, and can be deleted.
        if (keeping.isSomeUnread)
            section.append(whatever(ctx, port, 0));
        else
            section.append(emptyState('memory', keeping.isOn ? 'Nothing yet.' : 'Nothing is kept.', keeping.isOn ? 'What you write in the chat from now on is listed here.' : 'It’s off. Turn it on, and what you write from then on is listed here.'));
        return;
    }
    section.append(search(ctx, port));
    // Those of another search aren't what's looked for now.
    const isLooking = found.find !== port.wanted();
    const isSearch = port.wanted() !== '';
    const words = isLooking ? listed === 'failed' ? '' : 'Searching…' : isSearch ? foundSaid(found) : '';
    section.append(h('p', { class: 'muted said-found', 'aria-hidden': true }, words), hear(ctx, isLooking ? '' : words));
    const list = h('ul', { class: 'said-list', 'aria-busy': isLooking }, ...found.messages.map((message, at) => row(ctx, port, message, found.find, found.messages[at + 1] ?? found.messages[at - 1])));
    if (found.messages.length)
        section.append(list);
    if (found.hasMore) {
        const more = button('Show more', () => {
            void port.more().then(result => {
                if (!result.ok)
                    ctx.toast(result.message, true);
            });
        }, { variant: 'secondary', id: 'said-show-more' });
        more.setAttribute('data-focus-next', SAID_ID);
        section.append(h('div', { class: 'action-row' }, more));
    }
    section.append(whatever(ctx, port, keeping.count));
}
/** The way to it from the top of the page, past the list of memories. */
export function saidLink(ctx: AppContext): HTMLElement | null {
    const port = ctx.whatYouSaid;
    if (!port || port.listed() === 'off')
        return null;
    const count = port.keeping()?.count ?? 0;
    return button(count === 0 ? 'What you’ve said' : `What you’ve said: ${messagesOf(count)}`, () => { document.getElementById(SAID_ID)?.focus(); }, { variant: 'link', id: 'memory-to-said' });
}
/** The page is opened: nothing's looked for, and each long message is short again. */
export function saidOpened(ctx: AppContext): void {
    clearTimeout(typing);
    ctx.ui.saidFind = '';
    opened.clear();
    void ctx.whatYouSaid?.opened();
}
