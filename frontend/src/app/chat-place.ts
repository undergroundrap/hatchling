import type { Sight } from './chat-part.js';
/** A character of a chat, which the chat drawn anew has too: the message it's in, and how many come before it there. */
export interface Words {
    readonly message: string;
    readonly character: number;
}
/** A chat's box, as far as its place needs it: the page's, or a test's. */
export interface ChatBox {
    scrollTop: number;
    readonly scrollHeight: number;
    readonly clientHeight: number;
    readonly clientWidth: number;
    /** Whether the chat has earlier messages than those drawn: its top isn't the chat's then. */
    readonly hasEarlier: boolean;
    /** Whether it has later ones: its end isn't the chat's then. */
    readonly hasLater: boolean;
    /** The first words in sight and where they are, from the top of all there is to scroll. */
    first(): Words & {
        readonly top: number;
    } | null;
    /** Where those are now, or nowhere. */
    find(words: Words): number | null;
    /** What the look inside a file, known by `id`, shows now: nothing, when it failed, was closed or went with its file. */
    look(id: string): 'reading' | 'shown' | null;
}
/** The looks the owner opened where they are, which hold the chat there. */
interface Looking {
    /** Each one's id. */
    readonly ids: readonly string[];
    /** Whether any showed text yet: until then the owner has nothing to read there. */
    readonly shown: boolean;
    /** Whether the chat was near its end as the first was opened. */
    readonly near: boolean;
}
interface Place {
    /** Where the owner left it. */
    top: number;
    /** Left anywhere but at its end or its very top: the words at the top of what was in sight, and how far above that top they began. */
    held: Words & {
        readonly above: number;
    } | null;
    /** Left at its end, where every size keeps it. */
    atEnd: boolean;
    /** Left near enough its end to be taken along by new words. */
    near: boolean;
    /** What it measured when it was last looked at. */
    seen: {
        top: number;
        height: number;
        view: number;
        width: number;
        hasLater: boolean;
    };
    /** On its way to its end, as the owner asked. */
    going: boolean;
    /** The owner opened a look in it, and reads that: what makes it longer doesn't take them to its end. */
    looking?: Looking | undefined;
    /** What tells its words from others. */
    said: string;
}
/** Pixels above its end, up to which a chat is near it. */
const NEAR = 60;
const left = (box: ChatBox): number => box.scrollHeight - box.scrollTop - box.clientHeight;
const measured = (box: ChatBox): Place['seen'] => ({ top: box.scrollTop, height: box.scrollHeight, view: box.clientHeight, width: box.clientWidth, hasLater: box.hasLater });
/**
 * Where each chat was left. Only the owner moves one: another size, for a document beside it, a notice or a longer
 * draft, may show it elsewhere for as long as it lasts, and what the owner chose is kept: its end, its very top, or
 * else the words they had at the top, wherever another width or older messages put them (#1375). The browser would keep those
 * in sight too, and couldn't be told from the owner: `overflow-anchor` stops that.
 */
export class ChatPlaces {
    private readonly places = new Map<string, Place>();
    /** The chat `key` was scrolled, or given another size. Returns whether it's as good as at its end. */
    look(key: string, box: ChatBox): boolean {
        const place = this.places.get(key);
        if (!place)
            return this.leave(key, box);
        const { seen } = place;
        const isResized = seen.height !== box.scrollHeight || seen.view !== box.clientHeight;
        // With less to scroll, the browser puts it at its new end by itself. (The owner going up less than two pixels is nothing.)
        const isCut = box.scrollTop < seen.top && left(box) < 2;
        // Zoomed, the page's places are rounded to the screen's own pixels.
        const by = Math.abs(box.scrollTop - seen.top);
        const isMoved = (isResized ? by >= 1 : by > 0) && !isCut;
        if (isMoved && !(place.going && box.scrollTop > seen.top)) {
            // Scrolled as its width changes: back to the words first, which are elsewhere now, then on by as much as the owner went.
            // Not from where it was, if the browser had to put it at a nearer end. Further than what's in sight is no step but a jump.
            const step = box.scrollTop - Math.min(seen.top, box.scrollHeight - box.clientHeight);
            const isStep = Math.abs(step) < box.clientHeight && box.scrollTop > 0 && left(box) >= 2;
            if (seen.width !== box.clientWidth && isStep && !place.going) {
                this.put(place, box);
                box.scrollTop += step;
            }
            return this.leave(key, box);
        }
        if (isResized)
            this.put(place, box);
        place.seen = measured(box);
        return this.isNear(place, box);
    }
    /**
     * The chat `key` was drawn anew, in a box that's nowhere yet, with the words that `said` tells from others. Returns as
     * {@link look} does.
     */
    draw(key: string, box: ChatBox, said: string): boolean {
        const place = this.places.get(key) ?? { top: 0, held: null, atEnd: true, near: true, seen: measured(box), going: false, said };
        this.places.set(key, place);
        const { seen } = place;
        // Something else than words may be new in it too, and shows by its height. At another width that tells nothing: the same words are wrapped anew.
        const isNew = place.said !== said || (seen.height !== box.scrollHeight && seen.width === box.clientWidth);
        // Who saw its end is taken along, whether they left it there or its size showed it to them.
        const { looking } = place;
        const open = looking?.ids.filter(id => box.look(id) !== null) ?? [];
        // One that had nothing to show lets go: who was near its end is there again, past why there's nothing and any new words.
        if (looking && open.length === 0 && !looking.shown)
            Object.assign(place, { atEnd: looking.near, near: looking.near, looking: undefined });
        if (isNew && !place.looking && (place.near || (!seen.hasLater && seen.height - seen.top - seen.view < NEAR)))
            Object.assign(place, { atEnd: true, near: true });
        place.said = said;
        this.put(place, box);
        // Closed again, or gone with its file, new words take it along as they would from where it is now.
        if (place.looking && open.length === 0)
            Object.assign(place, { atEnd: left(box) < 2, near: left(box) < NEAR, looking: undefined });
        else if (place.looking)
            place.looking = { ...place.looking, ids: open, shown: place.looking.shown || open.some(id => box.look(id) === 'shown') };
        // Drawn only as far as an old message, it isn't at its end any more, nor taken along by new words. With those words
        // gone, or in another part of it than the one drawn, what's in sight now is what stays, whatever is added above it.
        // Left at its very top it holds no words, and is there no more once there are some before what's drawn.
        const isElsewhere = place.held === null ? box.hasEarlier : box.find(place.held) === null;
        if (isElsewhere || (box.hasLater && (place.atEnd || place.near)))
            return this.leave(key, box, place.looking);
        place.seen = measured(box);
        return this.isNear(place, box);
    }
    /** The owner opens or closes the look `id` in `key`: the words at the top of what's in sight stay there, even at its end, while it shows any. */
    stay(key: string, box: ChatBox, id: string): void {
        const { ids, shown, near } = this.places.get(key)?.looking ?? { ids: [], shown: box.look(id) === 'shown', near: left(box) < NEAR && !box.hasLater };
        this.leave(key, box, { ids: [...new Set([...ids, id])], shown, near });
    }
    /** The owner said something in `key`: it goes on at its end from here, as short as it may be. */
    end(key: string): void {
        const place = this.places.get(key);
        if (place)
            Object.assign(place, { atEnd: true, near: true, going: false, looking: undefined });
    }
    /** The owner asked for the end of `key`, and the box is on its way there. */
    go(key: string): void {
        const place = this.places.get(key);
        if (place)
            Object.assign(place, { atEnd: true, near: true, going: true, looking: undefined });
    }
    /** The owner asked for the first message of `key`, which isn't drawn yet: what's drawn next is another part, and its top is the chat's. */
    start(key: string): void {
        const place = this.places.get(key);
        if (place)
            Object.assign(place, { top: 0, held: null, atEnd: false, near: false, going: false, looking: undefined, seen: { ...place.seen, hasLater: true } });
    }
    /** Where the owner is in the chat `key`: at its end, or so near it that new words take them along, as in one nobody has seen yet; or at the message at the top of what they see. */
    sight(key: string): Sight {
        const place = this.places.get(key);
        return { isAtEnd: place?.near ?? true, top: place?.held?.message ?? null };
    }
    private isNear(place: Place, box: ChatBox): boolean {
        return !box.hasLater && (place.near || left(box) < NEAR);
    }
    private put(place: Place, box: ChatBox): void {
        const { held } = place;
        const now = held && box.find(held);
        // With those words gone from the chat, it's as far down as it was.
        box.scrollTop = place.atEnd ? box.scrollHeight : held && now !== null ? now + held.above : place.top;
    }
    /** Where the owner left it. */
    private leave(key: string, box: ChatBox, looking?: Looking): boolean {
        const atEnd = !looking && !box.hasLater && left(box) < 2;
        const near = !looking && !box.hasLater && left(box) < NEAR;
        const first = atEnd || (box.scrollTop <= 0 && !box.hasEarlier) ? null : box.first();
        const held = first && { message: first.message, character: first.character, above: box.scrollTop - first.top };
        this.places.set(key, { top: box.scrollTop, held, atEnd, near, seen: measured(box), going: false, looking, said: this.places.get(key)?.said ?? '' });
        return near;
    }
}
