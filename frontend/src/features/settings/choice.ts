// A choice in Settings with a button that applies it: the button is quiet
// while what's chosen is what's set, and what's chosen but not applied is
// still there when Settings is drawn again.
import { h, valueOf } from '../../components/dom.js';
/** What's chosen in Settings and not applied yet, each by what it's for. Settings forgets it when it closes. */
export type Unapplied = Map<string, string>;
export interface Choice {
    /** What it's for: another model's choice is another. */
    readonly key: string;
    /** What's set now, or null when that isn't known. */
    readonly current: string | null;
    readonly unapplied: Unapplied;
}
/** Why a button can't be pressed for a while, and what it says of itself meanwhile, if it's the one that was. */
export interface Waiting {
    readonly said: string;
    readonly now: string | null;
}
/** What a button holds: `label`, or while it's waited for, what's happening, in the room `label` takes. */
export function buttonWords(label: string, waiting: Waiting | null): HTMLElement | string {
    return waiting === null || waiting.now === null ? label : h('span', { class: 'waiting-label' }, h('span', { 'aria-hidden': true }, label), h('span', {}, waiting.now));
}
/** Makes `button` quiet, saying why, or as it was with none. It keeps the keyboard, so it isn't `disabled`. */
export function quieten(button: HTMLElement, why: string | null): void {
    if (why === null)
        ['aria-disabled', 'aria-description', 'data-tooltip'].forEach(name => { button.removeAttribute(name); });
    else {
        button.setAttribute('aria-disabled', 'true');
        button.setAttribute('aria-description', why);
        button.setAttribute('data-tooltip', why);
    }
}
/** What was chosen last for another `of` its kind and never applied, unless it's what's set here. */
function left(choice: Choice, of: string): string | null {
    const value = [...choice.unapplied].filter(([key]) => key !== choice.key && key.startsWith(of)).at(-1)?.[1].trim() ?? '';
    return value === '' || value === choice.current || choice.unapplied.has(choice.key) ? null : value;
}
/** What `choice` shows: what's chosen and not applied, if it can still be had, else what's set. `offered` is null when any can. */
export function chosenIn(choice: Choice, offered: readonly string[] | null): string {
    const kept = choice.unapplied.get(choice.key);
    return kept !== undefined && (offered === null || offered.includes(kept)) ? kept : choice.current ?? '';
}
/** Forgets `value` of `choice`, now it's set, unless something else was chosen meanwhile. */
export function applied(choice: Choice, value: string): void {
    if (choice.unapplied.get(choice.key)?.trim() === value.trim())
        choice.unapplied.delete(choice.key);
}
/** Why the press of `button` sent nothing, said beside it and by it: none when nothing is to be said. */
export function unsentBeside(button: HTMLElement, said: string | null): HTMLElement[] {
    if (said === null)
        return [];
    const id = `${button.id}-unsent`;
    button.setAttribute('aria-describedby', id);
    return [h('p', { class: 'choice-said', id, role: 'status' }, said)];
}
/**
 * `field`, named `name` and showing `value`, and the button that hands what's chosen in it to
 * `apply`. The button can't be pressed while that's what's set, and `isSet`
 * says so; nor while it's `waiting`. When what's set isn't known, there's
 * nothing to compare with, and it can be pressed.
 */
export function choiceForm(choice: Choice, parts: {
    readonly className: string;
    readonly label: string;
    readonly field: HTMLElement;
    readonly name: string;
    readonly value: string;
    readonly button: string;
    readonly id: string;
    readonly isSet: string;
    readonly waiting?: Waiting | null;
    /** For a choice that's tied to a model or its server: how the keys of its kind begin, and what's said of one that was made for another. */
    readonly left?: {
        readonly of: string;
        readonly says: (value: string) => string;
    };
    /** Why the last press sent nothing. */
    readonly unsent?: string | null;
    readonly apply: (value: string) => void;
}, ...more: HTMLElement[]): HTMLFormElement {
    const waiting = parts.waiting ?? null;
    const button = h('button', { class: 'button primary', type: 'submit', id: parts.id }, buttonWords(parts.button, waiting));
    const before = parts.left === undefined ? null : left(choice, parts.left.of);
    const earlier = before === null || parts.left === undefined ? null : h('p', { class: 'choice-said', role: 'status' }, parts.left.says(before));
    const form = h('form', { class: parts.className, 'aria-label': parts.label }, parts.field, button, ...(earlier === null ? [] : [earlier]), ...unsentBeside(button, parts.unsent ?? null), ...more);
    const show = (value: string): void => {
        const isSet = value.trim() === choice.current;
        if (isSet)
            choice.unapplied.delete(choice.key);
        quieten(button, waiting?.said ?? (isSet ? parts.isSet : null));
    };
    form.addEventListener('input', () => {
        const value = valueOf(form, parts.name);
        // Something chosen here is in the place of what was chosen for another.
        if (earlier !== null && parts.left !== undefined) {
            const { of } = parts.left;
            [...choice.unapplied.keys()].filter(key => key.startsWith(of)).forEach(key => { choice.unapplied.delete(key); });
            earlier.remove();
        }
        choice.unapplied.set(choice.key, value);
        show(value);
    });
    show(parts.value);
    form.addEventListener('submit', (event) => {
        event.preventDefault();
        const value = valueOf(form, parts.name).trim();
        if (waiting === null && value !== choice.current)
            parts.apply(value);
    });
    return form;
}
