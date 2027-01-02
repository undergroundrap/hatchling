// A message longer than one may be (#1602): said over its box as soon as it
// is, by how much, and what can be done. It isn't sent, and its words stay,
// however they came there: by hand, pasted, or quoted from a post.
import type { AppContext } from '../../app/context.js';
import { MOST_MESSAGE, overBy } from '../../session/limits.js';
import { offersFiles } from './file-in.js';
/** Why `text` can't be sent in the chat that's open, when it's too long. A file is named where the chat takes them. */
export function tooLong(ctx: AppContext, text: string): string | null {
    const by = overBy(text.trim(), MOST_MESSAGE);
    return by === null ? null : `Too long to send, by about ${by}. ${offersFiles(ctx) ? 'Shorten it, send it in parts, or put it in a text file and add that with +.' : 'Shorten it, or send it in parts.'}`;
}
/** The chat whose message was last said to be too long, and is still. */
const saidIn = new WeakMap<AppContext, string>();
/** Tells who hears the page that the message became too long (`words`), or fits again: not each key's count, which stays in the box's description. */
export function sayTooLong(ctx: AppContext, words: string | null): void {
    const { chatId } = ctx.ui;
    const isSaid = saidIn.get(ctx) === chatId;
    if (words !== null && !isSaid) {
        saidIn.set(ctx, chatId);
        ctx.hear(words);
    }
    else if (words === null && saidIn.delete(ctx) && isSaid)
        ctx.hear(ctx.ui.draft.trim() === '' ? '' : 'Your message is no longer too long.');
}
