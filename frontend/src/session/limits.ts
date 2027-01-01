// The most Hatchling takes of a thing, in bytes of UTF-8, as it counts them:
// each is the broker's own number, and stands here once for the whole app.
// tests/unit/limits.test.mjs reads them from the broker's source. What's too
// long is refused here in words, before it's sent: the broker says no more
// than that it couldn't read it, and a longer frame ends the connection
// (#1602).
/** One chat message's words: MAX_INGRESS_TEXT_BYTES in hatchling-channel's hub.rs. */
export const MOST_MESSAGE = 16 * 1024;
/** One request, as it's sent: MAX_FRAME_BYTES in hatchling-core's framing.rs. */
export const MOST_FRAME = 64 * 1024;
/** One memory's words: MAX_PROPOSAL_BYTES in the broker's memory_keep.rs, which memory_proposal.rs checks an owner's by. */
export const MOST_MEMORY = 1000;
/** A MEMORY file that's saved: MAX_SAVE_BYTES in the broker's memory_document.rs. */
export const MOST_MEMORY_FILE = 48 * 1024;
/** The memories a MEMORY file that's saved has: MAX_BULLETS in the broker's memory_document.rs. Not bytes, but how many. */
export const MOST_MEMORIES = 500;
export function utf8Bytes(text: string): number {
    return new TextEncoder().encode(text).length;
}
/** Whether `text` is within `most` bytes. A unit of the text takes three at most, so a short one isn't counted. */
export function fitsIn(text: string, most: number): boolean {
    return text.length * 3 <= most || utf8Bytes(text) <= most;
}
/** How much `text` is over `most` bytes, in words: how many characters would have to go from its end. Null when it fits. */
export function overBy(text: string, most: number): string | null {
    if (fitsIn(text, most))
        return null;
    let [left, at, characters] = [utf8Bytes(text) - most, text.length, 0];
    while (left > 0) {
        const isPair = (text.codePointAt(at - 2) ?? 0) > 0xffff;
        const unit = text.charCodeAt(at - 1);
        left -= isPair ? 4 : unit < 0x80 ? 1 : unit < 0x800 ? 2 : 3;
        at -= isPair ? 2 : 1;
        characters++;
    }
    return characters === 1 ? '1 character' : `${characters.toLocaleString('en')} characters`;
}
