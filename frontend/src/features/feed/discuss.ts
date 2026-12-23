// Discussing a post of the live Feed: the post quoted in the chat box, for the
// owner to write under and send. Its text is the agent's, from whatever that
// run read, so every line of it is marked as a quote, whatever breaks its
// lines, and a character that can't be seen is written as its code point.
// Nothing is sent.
//
// The broker takes a message of three paragraphs or more for one with someone
// else's words in it (conversation_taint.rs, `pasted`), and so keeps none of
// them as the owner's without asking. So whatever the post holds, and with
// nothing written under it, there are three: a line before it, the post, and a
// line after it.
import type { AppContext } from '../../app/context.js';
import type { DeepReadonly, FeedPost } from '../../protocol/models.js';
import { isUntitled } from '../../session/feed.js';
import { revealedText } from '../approvals/fields.js';
/** The most a chat message holds, in UTF-8 bytes: MAX_INGRESS_TEXT_BYTES in the broker's hatchling-channel. */
const MOST_MESSAGE = 16 * 1024;
/** The most of it a quote takes, in UTF-8 bytes, so there's room for the owner's words. */
export const MOST_QUOTE = 4000;
/** What ends a quote: the owner's words come after it. */
const END = 'That’s the end of what Hatchling wrote.';
/** The owner's own chat with Hatchling: the one the app may send in. */
const MAIN = 'main';
const bytes = (text: string): number => new TextEncoder().encode(text).length;
/** As much of `text`'s start as takes `most` bytes, cut between characters. */
function within(text: string, most: number): string {
    let [kept, left] = ['', most];
    for (const character of text) {
        left -= bytes(character);
        if (left < 0)
            break;
        kept += character;
    }
    return kept;
}
/** The lines of `text` as they're quoted: at every line break there is, runs of spaces as one, and never two empty ones together. */
function linesOf(text: string): readonly string[] {
    return text.trim().split(/\r\n|[\n\v\f\r\u0085\u2028\u2029]/u).map(line => revealedText(line).replace(/\s+/gu, ' ').trim()).filter((line, at, all) => line !== '' || all[at - 1] !== '');
}
/** A post as it's quoted. */
type Quoted = Pick<DeepReadonly<FeedPost>, 'title' | 'body'>;
/** What the chat box is given of `post`: whose words they are, then the post, each line a quote, where it ends, and an empty line to write under. */
export function postQuote(post: Quoted): string {
    const title = isUntitled(post) ? [] : linesOf(post.title);
    const quoted: string[] = [];
    let left = MOST_QUOTE;
    let cut = false;
    for (const [at, line] of [...title, ...linesOf(post.body)].entries()) {
        if (at === title.length && at > 0)
            quoted.push('');
        const whole = line === '' ? '>' : `> ${line}`;
        if (bytes(whole) >= left) {
            quoted.push(within(whole, left), '> […]');
            cut = true;
            break;
        }
        quoted.push(whole);
        left -= bytes(whole) + 1;
    }
    return `About this post on my Feed page, which Hatchling wrote${cut ? ' (only its start is here)' : ''}:\n\n${quoted.join('\n')}\n\n${END}\n\n`;
}
/** Puts `post` in the chat box of the owner's own chat, under what's already written there, and the keyboard after it. Quoted there already, it isn't again. */
export function discussPost(ctx: Pick<AppContext, 'ui' | 'navigate' | 'prefillComposer' | 'toast'>, post: Quoted): void {
    if (ctx.ui.chatId !== MAIN)
        ctx.navigate('chat', MAIN);
    const quote = postQuote(post);
    const draft = ctx.ui.draft;
    ctx.prefillComposer(draft.includes(quote.trimEnd()) ? '\n' : draft.trim() === '' ? quote : `\n${quote}`);
    if (bytes(ctx.ui.draft.trim()) > MOST_MESSAGE)
        ctx.toast('That’s more than one message can hold. Shorten it before you send it.', true);
}
