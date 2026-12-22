/** A chat's box, as far as its place needs it: an element, or a test's. */
export interface ChatBox {
    scrollTop: number;
    readonly scrollHeight: number;
    readonly clientHeight: number;
    readonly clientWidth: number;
}
interface Place {
    /** Where the owner left it. */
    top: number;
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
    };
    /** On its way to its end, as the owner asked. */
    going: boolean;
    /** What tells its words from others. */
    said: string;
}
/** Pixels above its end, up to which a chat is near it. */
const NEAR = 60;
const left = (box: ChatBox): number => box.scrollHeight - box.scrollTop - box.clientHeight;
const measured = (box: ChatBox): Place['seen'] => ({ top: box.scrollTop, height: box.scrollHeight, view: box.clientHeight, width: box.clientWidth });
/**
 * Where each chat was left. Only the owner moves one: another size, for a document beside it, a notice or a longer
 * draft, may show it elsewhere for as long as it lasts, and what the owner chose is kept. The browser would move it too,
 * to keep the words in sight where they are, and couldn't be told from the owner: `overflow-anchor` stops that.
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
        if (isMoved && !(place.going && box.scrollTop > seen.top))
            return this.leave(key, box);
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
        const place = this.places.get(key) ?? { top: 0, atEnd: true, near: true, seen: measured(box), going: false, said };
        this.places.set(key, place);
        const { seen } = place;
        // Something else than words may be new in it too, and shows by its height. At another width that tells nothing: the same words are wrapped anew.
        const isNew = place.said !== said || (seen.height !== box.scrollHeight && seen.width === box.clientWidth);
        // Who saw its end is taken along, whether they left it there or its size showed it to them.
        if (isNew && (place.near || seen.height - seen.top - seen.view < NEAR))
            place.atEnd = true;
        place.said = said;
        this.put(place, box);
        place.seen = measured(box);
        return this.isNear(place, box);
    }
    /** The owner asked for the end of `key`, and the box is on its way there. */
    go(key: string): void {
        const place = this.places.get(key);
        if (place)
            Object.assign(place, { atEnd: true, near: true, going: true });
    }
    private isNear(place: Place, box: ChatBox): boolean {
        return place.near || left(box) < NEAR;
    }
    private put(place: Place, box: ChatBox): void {
        box.scrollTop = place.atEnd ? box.scrollHeight : place.top;
    }
    /** Where the owner left it. */
    private leave(key: string, box: ChatBox): boolean {
        const near = left(box) < NEAR;
        this.places.set(key, { top: box.scrollTop, atEnd: left(box) < 2, near, seen: measured(box), going: false, said: this.places.get(key)?.said ?? '' });
        return near;
    }
}
