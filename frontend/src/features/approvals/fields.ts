// The fields of an approval request, as the owner reviews them (WO-027).
//
// The broker sends what it resolved and what the agent wrote, labeled. The
// review keeps that order and that label, shows each value whole and as
// inert text in its own direction, and shows every character a reviewer
// couldn't otherwise see (a direction override, a zero-width joiner) as its
// code point. The action that runs is the broker's record, never this view:
// the view only makes sure nothing in it is hidden or reordered.
import type { ItemOrigin, ReviewField } from '../../session/task-approvals.js';
import { h } from '../../components/dom.js';
/** One piece of a value: text shown as it is, or a hidden character, shown as its code point. */
export type Segment = {
    readonly text: string;
} | {
    readonly hidden: string;
};
/**
 * Characters a reviewer can't see, or that reorder the text around them:
 * format characters (direction controls, zero-width characters, the soft
 * hyphen, tag characters), every code point Unicode says to draw as nothing
 * where it isn't supported (variation selectors, the Hangul fillers, the
 * combining grapheme joiner, unassigned ones a browser draws as nothing),
 * control characters but tab and line breaks, and the characters drawn as an
 * empty space that Unicode doesn't call one, which no property lists: the
 * blank Braille pattern, the null notehead, the blank hieroglyphs and the
 * Khitan filler.
 */
const HIDDEN = /\p{Cf}|\p{Default_Ignorable_Code_Point}|[^\P{Cc}\t\n\r]|[\u2800\u{1D159}\u{13441}\u{13442}\u{16FE4}]/u;
/** `U+` and the code point of `character`, in hex. */
function codePoint(character: string): string {
    return `U+${(character.codePointAt(0) ?? 0).toString(16).toUpperCase().padStart(4, '0')}`;
}
/** `text` in pieces: runs of visible text, and each hidden character on its own. */
export function revealSegments(text: string): readonly Segment[] {
    const segments: Segment[] = [];
    let run = '';
    for (const character of text) {
        if (HIDDEN.test(character)) {
            if (run !== '')
                segments.push({ text: run });
            run = '';
            segments.push({ hidden: codePoint(character) });
        }
        else
            run += character;
    }
    if (run !== '')
        segments.push({ text: run });
    return segments;
}
/** The broker's fields first, then the agent's, each kind in the order it came. */
export function reviewOrder(fields: readonly ReviewField[]): readonly ReviewField[] {
    return [...fields.filter(field => field.source === 'broker'), ...fields.filter(field => field.source === 'agent')];
}
/** `text` with each hidden character written as its code point, for a label read aloud. */
export function revealedText(text: string): string {
    return revealSegments(text).map(segment => 'hidden' in segment ? `⟨${segment.hidden}⟩` : segment.text).join('');
}
/** `text` as it runs in a line, each hidden character shown as its code point. */
export function revealedRun(text: string): DocumentFragment {
    const fragment = document.createDocumentFragment();
    for (const segment of revealSegments(text))
        fragment.append('hidden' in segment
            ? h('span', { class: 'task-approval-hidden', title: `Hidden character ${segment.hidden}` }, `⟨${segment.hidden}⟩`)
            : document.createTextNode(segment.text));
    return fragment;
}
/** A value as inert text in an isolated direction, each hidden character shown as its code point. */
export function revealedValue(value: string): HTMLElement {
    const parts = revealSegments(value).map(segment => 'hidden' in segment
        ? h('span', { class: 'task-approval-hidden', title: `Hidden character ${segment.hidden}` }, `⟨${segment.hidden}⟩`)
        : segment.text);
    return h('bdi', { dir: 'auto', class: 'task-approval-value' }, ...parts);
}
/**
 * A program as the owner reads it before a yes, or reads it back (WO-079):
 * every line of it, numbered, none folded away or cut, a long one going on
 * below itself. Hidden characters are shown as everywhere here.
 */
export function programLines(text: string, name: string): HTMLElement {
    // The end of the last line is no line of its own.
    const lines = text.replace(/\n$/u, '').split('\n');
    return h('ol', { class: 'program-lines', role: 'list', dir: 'ltr', 'aria-label': name }, ...lines.map(line => h('li', {}, h('code', {}, revealedRun(line)))));
}
/** Which of a batch's items are kept, and how to change that: the card's Keep boxes (WO-055). */
export interface ItemChoice {
    readonly kept: ReadonlySet<number>;
    /** Where each comes from: one that wasn't on the card from the start starts unticked, and says so. */
    readonly origins?: readonly ItemOrigin[] | undefined;
    readonly choose: (place: number, keep: boolean) => void;
    readonly disabled: boolean;
}
const ARRIVED = { first: '', later: 'New on this card. Tick it to keep it.', unknown: 'This card changed before it got to this page. Tick it to keep it.' } as const;
/** A batch's items (WO-055), numbered in order, each with its own fields in review order, and a Keep box on each when they can be chosen. */
export function reviewItems(items: readonly (readonly ReviewField[])[], choice?: ItemChoice): HTMLElement {
    return h('ol', { class: 'task-approval-items' }, ...items.map((fields, place) => {
        const item = h('li', { class: 'task-approval-item' }, reviewFields(fields));
        if (choice !== undefined) {
            const box = h('input', { type: 'checkbox', checked: choice.kept.has(place), disabled: choice.disabled, 'aria-label': `Keep memory ${place + 1}` });
            box.addEventListener('change', () => choice.choose(place, box.checked));
            const arrived = ARRIVED[choice.origins?.[place]?.arrived ?? 'first'];
            item.append(h('label', { class: 'task-approval-keep' }, box, h('span', {}, 'Keep')), ...(arrived === '' ? [] : [h('p', { class: 'task-approval-added' }, arrived)]));
        }
        return item;
    }));
}
/** A request's fields, in review order, the agent's labeled as the agent's. */
export function reviewFields(fields: readonly ReviewField[]): HTMLElement {
    const list = h('dl', { class: 'task-approval-fields' });
    for (const field of reviewOrder(fields)) {
        const label = field.source === 'agent'
            ? h('dt', {}, h('span', {}, field.label), h('span', { class: 'task-approval-source' }, 'From the agent'))
            : h('dt', {}, h('span', {}, field.label));
        list.append(h('div', { class: `task-approval-field ${field.source}` }, label, h('dd', {}, field.code === true ? programLines(field.value, field.label) : revealedValue(field.value))));
    }
    return list;
}
