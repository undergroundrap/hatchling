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
/** What `choice` shows: what's chosen and not applied, if it can still be had, else what's set. `offered` is null when any can. */
export function chosenIn(choice: Choice, offered: readonly string[] | null): string {
    const kept = choice.unapplied.get(choice.key);
    return kept !== undefined && (offered === null || offered.includes(kept)) ? kept : choice.current ?? '';
}
/** Forgets `value` of `choice`, now it's set, unless something else was chosen meanwhile. */
export function applied(choice: Choice, value: string): void {
    if (choice.unapplied.get(choice.key) === value)
        choice.unapplied.delete(choice.key);
}
/**
 * `field`, named `name` and showing `value`, and the button that hands what's chosen in it to
 * `apply`. The button can't be pressed while that's what's set, and `isSet`
 * says so. It keeps the keyboard then, so it isn't `disabled`. When what's
 * set isn't known, there's nothing to compare with, and it can be pressed.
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
    readonly apply: (value: string) => void;
}, ...more: HTMLElement[]): HTMLFormElement {
    const button = h('button', { class: 'button primary', type: 'submit', id: parts.id }, parts.button);
    const form = h('form', { class: parts.className, 'aria-label': parts.label }, parts.field, button, ...more);
    const show = (value: string): void => {
        if (value === choice.current) {
            choice.unapplied.delete(choice.key);
            button.setAttribute('aria-disabled', 'true');
            button.setAttribute('aria-description', parts.isSet);
            button.setAttribute('data-tooltip', parts.isSet);
        }
        else
            ['aria-disabled', 'aria-description', 'data-tooltip'].forEach(name => { button.removeAttribute(name); });
    };
    const chosen = (): string => valueOf(form, parts.name).trim();
    form.addEventListener('input', () => {
        const value = chosen();
        choice.unapplied.set(choice.key, value);
        show(value);
    });
    show(parts.value);
    form.addEventListener('submit', (event) => {
        event.preventDefault();
        const value = chosen();
        if (value !== choice.current)
            parts.apply(value);
    });
    return form;
}
