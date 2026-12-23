import { findAgain, h } from './dom.js';
import { onlyWhenMeant } from './settled.js';
import { iconButton, button } from './ui.js';
export interface DialogRef {
    element: HTMLDialogElement;
    body: HTMLElement;
    close(): void;
    /** While `on`, only `close()` closes it: not Escape, its button, a press beside it or another page. */
    hold(on: boolean): void;
}
let nextDialogId = 0;
export class DialogManager {
    /** Those that stay until what they wait for is answered. */
    private readonly held = new Set<HTMLElement>();
    constructor(private readonly root: HTMLElement, private readonly afterClose?: () => void) { }
    open(title: string, content: HTMLElement, className = ''): DialogRef {
        nextDialogId++;
        const label = `dialog-title-${nextDialogId}`;
        const dialog = h('dialog', { class: `dialog ${className}`, 'aria-labelledby': label });
        const body = h('div', { class: 'dialog-body' }, content);
        const opener = document.activeElement;
        const find = opener instanceof HTMLElement && opener !== document.body ? findAgain(document.body, opener) : null;
        let closed = false;
        const close = (): void => {
            if (closed)
                return;
            closed = true;
            this.held.delete(dialog);
            dialog.close();
            dialog.remove();
            // The browser gives the keyboard back to what opened it, unless the page was drawn anew meanwhile.
            if (find !== null && document.activeElement === document.body)
                (find() ?? document.getElementById('main'))?.focus({ preventScroll: true });
            this.afterClose?.();
        };
        /** Closes it for the owner, unless it's held. */
        const leave = (): void => {
            if (!this.held.has(dialog))
                close();
        };
        const leaving = iconButton('close', `Close ${title}`, leave);
        const hold = (on: boolean): void => {
            if (on)
                this.held.add(dialog);
            else
                this.held.delete(dialog);
            // Not `disabled`: it keeps the keyboard, were it there.
            leaving.setAttribute('aria-disabled', String(on));
        };
        const header = h('header', { class: 'dialog-header' }, h('h2', { id: label }, title), leaving);
        dialog.append(header, body);
        this.root.append(dialog);
        dialog.addEventListener('cancel', (event) => { event.preventDefault(); leave(); });
        // A browser may close it all the same, on a second Escape or a phone's Back: held, it's shown again.
        dialog.addEventListener('close', () => {
            if (this.held.has(dialog))
                dialog.showModal();
        });
        const isOutside = (event: MouseEvent): boolean => {
            const bounds = dialog.getBoundingClientRect();
            return event.target === dialog && (event.clientX < bounds.left || event.clientX > bounds.right || event.clientY < bounds.top || event.clientY > bounds.bottom);
        };
        // A drag that began inside, to select words, ends in a click on the dialog too.
        let pressedOutside = false;
        dialog.addEventListener('pointerdown', (event) => { pressedOutside = isOutside(event); });
        dialog.addEventListener('click', (event) => {
            if (pressedOutside && isOutside(event))
                leave();
        });
        dialog.addEventListener('keydown', (event) => {
            if (event.key === 'Escape' && this.held.has(dialog))
                event.preventDefault();
            if (event.key !== 'Tab')
                return;
            const focusable = [...dialog.querySelectorAll<HTMLElement>('button:not([disabled]),input:not([disabled]),textarea:not([disabled]),select:not([disabled]),a[href],summary,[tabindex="0"]')].filter((element) => element.getClientRects().length > 0 && element.tabIndex >= 0);
            const first = focusable[0];
            const last = focusable.at(-1);
            if (!first || !last)
                return;
            if (event.shiftKey && document.activeElement === first) {
                event.preventDefault();
                last.focus();
            }
            else if (!event.shiftKey && document.activeElement === last) {
                event.preventDefault();
                first.focus();
            }
        });
        dialog.showModal();
        return { element: dialog, body, close, hold };
    }
    confirm(title: string, description: string, action: () => void, options: {
        label?: string;
        danger?: boolean;
        /** Closed without its action, by Cancel, Escape or another way (WO-059). */
        cancelled?: () => void;
        /** It's a yes to what the agent asks for: a second press on what opened this isn't one. */
        isAnswer?: boolean;
        /** What the owner is asked about, shown whole under the description (#526). */
        detail?: HTMLElement;
    } = {}): void {
        const content = h('div', { class: 'confirm-content' }, h('p', {}, description), options.detail);
        const ref = this.open(title, content, 'confirm-dialog');
        let acted = false;
        const cancelled = options.cancelled;
        if (cancelled)
            ref.element.addEventListener('close', () => {
                if (!acted)
                    cancelled();
            });
        const actions = h('div', { class: 'dialog-actions' }, button('Cancel', ref.close), button(options.label ?? 'Confirm', () => { acted = true; ref.close(); action(); }, { variant: options.danger ? 'danger' : 'primary' }));
        if (options.isAnswer)
            onlyWhenMeant(actions, `${title} ${nextDialogId}`);
        content.append(actions);
    }
    /** Closes each, but one that's held: that one goes only with the app itself, `whole`. */
    closeAll(whole = false): void {
        for (const dialog of this.root.querySelectorAll<HTMLDialogElement>('dialog.dialog')) {
            if (this.held.has(dialog) && !whole)
                continue;
            this.held.delete(dialog);
            dialog.close();
            dialog.remove();
        }
        this.afterClose?.();
    }
}
