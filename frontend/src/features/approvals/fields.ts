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
/** A hidden character, `point`, as its code point. */
const hiddenMark = (point: string): HTMLElement => h('span', { class: 'task-approval-hidden', title: `Hidden character ${point}` }, `⟨${point}⟩`);
/** `text` as it runs in a line, each hidden character shown as its code point. */
export function revealedRun(text: string): DocumentFragment {
    const fragment = document.createDocumentFragment();
    for (const segment of revealSegments(text))
        fragment.append('hidden' in segment ? hiddenMark(segment.hidden) : document.createTextNode(segment.text));
    return fragment;
}
/** A value as inert text in an isolated direction, each hidden character shown as its code point. */
export function revealedValue(value: string): HTMLElement {
    const parts = revealSegments(value).map(segment => 'hidden' in segment ? hiddenMark(segment.hidden) : segment.text);
    return h('bdi', { dir: 'auto', class: 'task-approval-value' }, ...parts);
}
/**
 * Letters that may be taken for plain ones, or for others, and whatever else
 * Python takes in a name, by range. With them goes each letter that isn't
 * plain, one of Western and Central Europe's, or East Asian. The broker counts
 * the same ones (`look_alike` in its `approved_script.rs`), and a test holds
 * the two together, as it does the ranges of [[EAST_ASIAN]].
 */
const LOOK_ALIKE = String.raw `\u{B7}\u{131}\u{180}-\u{10FF}\u{1200}-\u{1FFF}\u{203F}-\u{2040}\u{2054}\u{20D0}-\u{20F0}\u{2118}\u{212E}\u{2C00}-\u{2DFF}\u{302A}-\u{302F}\u{A000}-\u{A95F}\u{A980}-\u{ABFF}\u{FB00}-\u{FDFF}\u{FE20}-\u{FE2F}\u{FE70}-\u{FEFE}\u{10000}-\u{1AFFF}\u{1B170}-\u{1EFFF}`;
/** Chinese, Japanese and Korean letters, by range (the broker's `east_asian`). */
const EAST_ASIAN = String.raw `\u{1100}-\u{11FF}\u{3005}-\u{3007}\u{3021}-\u{3029}\u{3031}-\u{303C}\u{3041}-\u{318E}\u{31A0}-\u{31BF}\u{31F0}-\u{31FF}\u{3400}-\u{4DBF}\u{4E00}-\u{9FFF}\u{A960}-\u{A97C}\u{AC00}-\u{D7FB}\u{F900}-\u{FAFF}\u{FF65}-\u{FF9F}\u{1B000}-\u{1B16F}\u{20000}-\u{3FFFF}`;
/** A word of a program: what may be taken for one, to whoever reads it. */
const WORD = new RegExp(String.raw `[\p{Alphabetic}\p{N}_${LOOK_ALIKE}${EAST_ASIAN}]+`, 'gu');
/** The letters to box in a word. */
const OTHER = new RegExp(String.raw `(?:[${LOOK_ALIKE}]|(?![A-Za-z\u{C0}-\u{17E}${EAST_ASIAN}])\p{Alphabetic})+`, 'gu');
/** Those in a word with plain letters or digits, where a `ー` or a `ニ` passes for a sign. */
const OTHER_BESIDE_PLAIN = new RegExp(String.raw `(?:[${LOOK_ALIKE}${EAST_ASIAN}]|(?![A-Za-z\u{C0}-\u{17E}])\p{Alphabetic})+`, 'gu');
/** The runs of letters in `text` that may be taken for plain ones, each with where it is: what the broker names the line of (its `marked`). */
export function otherLetters(text: string): readonly {
    readonly at: number;
    readonly letters: string;
}[] {
    return [...text.matchAll(WORD)].flatMap(word => [...word[0].matchAll(/[A-Za-z0-9]/u.test(word[0]) ? OTHER_BESIDE_PLAIN : OTHER)].map(run => ({ at: word.index + run.index, letters: run[0] })));
}
/** `letters`, all of them [[otherLetters]]: in a box, with what they are for a screen reader. */
function boxed(letters: string): HTMLElement {
    const all = [...letters];
    const points = all.map(codePoint).join(' ');
    return h('mark', { class: 'program-other', title: `Not plain letters: ${points}` }, h('span', { class: 'sr-only' }, all.length === 1 ? `Not a plain letter, ${points}: ` : `${all.length} letters that aren’t plain: `), letters);
}
/** A line of a program: its hidden characters as code points, and each letter that may be taken for a plain one in a box. */
function programLine(line: string): (HTMLElement | string)[] {
    return revealSegments(line).flatMap(segment => {
        if ('hidden' in segment)
            return [hiddenMark(segment.hidden)];
        const parts: (HTMLElement | string)[] = [];
        let from = 0;
        for (const { at, letters } of otherLetters(segment.text)) {
            parts.push(segment.text.slice(from, at), boxed(letters));
            from = at + letters.length;
        }
        return [...parts, segment.text.slice(from)].filter(part => part !== '');
    });
}
/**
 * A program as the owner reads it before a yes, or reads it back (WO-079):
 * every line of it, numbered, none folded away or cut, a long one going on
 * below itself. Hidden characters are shown as everywhere here. Letters are
 * laid out left to right in the order the program has them, whatever
 * alphabet they're of, and each that may be taken for a plain one is boxed.
 */
export function programLines(text: string, name: string): HTMLElement {
    // The end of the last line is no line of its own.
    const lines = text.replace(/\n$/u, '').split('\n');
    const legend = otherLetters(text).length === 0 ? null : h('p', { class: 'program-legend' }, 'A letter in a box isn’t a plain one. It may look like one, and make a word that isn’t the one you read.');
    return h('div', { class: 'program' }, legend, h('ol', { class: 'program-lines', role: 'list', dir: 'ltr', 'aria-label': name }, ...lines.map(line => h('li', {}, h('code', {}, ...programLine(line))))));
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
