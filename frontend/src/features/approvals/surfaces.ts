import { domainPendingCount } from './domain.js';
import type { AppContext } from '../../app/context.js';
import type { IconName } from '../../protocol/models.js';
import type { ApprovalDecision, ApprovalStatus, TaskApproval } from '../../session/task-approvals.js';
import { h, opensKeyboard } from '../../components/dom.js';
import { icon } from '../../components/icons.js';
import { button, iconButton } from '../../components/ui.js';
import { avatarSource } from '../context/presence.js';
import { reviewFields, reviewItems } from './fields.js';
const labels: Record<ApprovalStatus, string> = { pending: 'Pending approval', 'allowed-once': 'Allowed once', 'allowed-task': 'Allowed for this task', 'allowed-day': 'Allowed for 24 hours', 'allowed-always': 'Always allowed', denied: 'Declined', expired: 'Timed out', cancelled: 'Cancelled' };
const selected = new WeakMap<AppContext, Map<string, string>>();
/** The request each chat shows of those that wait in it, by the chat. */
function selectedIn(ctx: AppContext): Map<string, string> {
    const chosen = selected.get(ctx) ?? new Map<string, string>();
    selected.set(ctx, chosen);
    return chosen;
}
export function approvalLabel(status: ApprovalStatus): string { return labels[status]; }
function glyph(request: TaskApproval): IconName { return request.kind === 'network' ? 'globe' : request.kind === 'tool' ? 'code' : 'link'; }
function openHistory(ctx: AppContext): void {
    if (document.body.classList.contains('has-browser-session'))
        ctx.dock.close();
    ctx.ui.contextTab = 'approvals';
    ctx.ui.contextOpen = true;
    ctx.render();
    document.getElementById('context-tab-approvals')?.focus({ preventScroll: true });
}
/** A batch card's Keep boxes as chosen on one revision, by each item's place on it. */
interface Kept {
    readonly revision: number;
    /** Each item's words, which it's known by on the next revision. */
    readonly items: readonly string[];
    readonly kept: Set<number>;
    /** Those that came to a card that was already waiting, and that the owner hasn't ticked. */
    readonly added: ReadonlySet<number>;
}
const keeping = new Map<string, Kept>();
/**
 * The items kept of `request`, a batch, as chosen on its current revision. A
 * card starts with them all. What a new revision adds, or words anew, isn't
 * ticked until the owner does that, and the rest stays as it was: an answer
 * never keeps a memory that wasn't on the card as it was first shown, unless
 * they chose it.
 */
function keptOf(request: TaskApproval): Kept {
    const before = keeping.get(request.id);
    if (before?.revision === request.revision)
        return before;
    const items = (request.items ?? []).map(fields => JSON.stringify(fields));
    // Each item of before is one of now at most.
    const left: (string | null)[] = [...before?.items ?? []];
    const kept = new Set<number>(), added = new Set<number>();
    for (const [place, item] of items.entries()) {
        const was = left.indexOf(item);
        if (was !== -1)
            left[was] = null;
        if (before === undefined || before.kept.has(was))
            kept.add(place);
        else if (was === -1 || before.added.has(was))
            added.add(place);
    }
    const now = { revision: request.revision, items, kept, added };
    keeping.set(request.id, now);
    return now;
}
/** How long a card that takes another's place, a new revision of it, or one whose answers just moved, takes no answer: a press meant for what was there may be on its way. */
const SETTLE_MS = 500;
/** The card on the screen, or the last that was: which, on which revision, whether it was one of many, from when its answers and its arrows count, and when it went. */
const shown = new WeakMap<AppContext, Drawn & {
    readonly card: string;
    readonly isOneOfMany: boolean;
    gone: number | null;
}>();
interface Drawn {
    readonly answers: number;
    readonly arrows: number;
}
/**
 * From when a press on what `request` has at its foot, drawn now, is meant for
 * it. `isOneOfMany`, that the line under the answers says so: they move up as
 * it comes, and its arrows are where they were.
 */
function settledAt(ctx: AppContext, request: TaskApproval, isOneOfMany: boolean): Drawn {
    const card = `${request.revision} ${request.id}`, now = performance.now(), last = shown.get(ctx);
    if (last?.card === card && last.isOneOfMany === isOneOfMany) {
        last.gone = null;
        return last;
    }
    const settled = last !== undefined && (last.gone === null || now - last.gone < SETTLE_MS) ? now + SETTLE_MS : 0;
    // From one to the next with the arrows, they stay, and are pressed as fast as the owner likes.
    const drawn = { card, isOneOfMany, answers: settled, arrows: last?.isOneOfMany === true ? last.arrows : settled, gone: null };
    shown.set(ctx, drawn);
    return drawn;
}
/** Drops a press on what's in `place` that was made before `settled`, or by a key that's held down since before. Nothing is said of it. */
function takeFrom(settled: number, place: HTMLElement): void {
    place.addEventListener('click', event => {
        if (event.timeStamp < settled) {
            event.preventDefault();
            event.stopPropagation();
        }
    }, { capture: true });
    place.addEventListener('keydown', event => {
        if (event.repeat && (event.key === 'Enter' || event.key === ' '))
            event.preventDefault();
    });
}
function cardId(request: TaskApproval): string { return `task-approval-${request.id}`; }
function decisionActions(ctx: AppContext, request: TaskApproval): HTMLElement {
    const feedback = ctx.approvals.state(request.id);
    const offline = ctx.delivery.connection.kind !== 'ready';
    const blocked = ctx.state.chats.find(chat => chat.id === request.chatId)?.archived === true;
    const busy = feedback?.phase === 'submitting' || feedback?.phase === 'checking';
    const actions = h('div', { class: 'task-approval-actions' });
    if (feedback?.phase === 'unknown' || feedback?.phase === 'checking') {
        actions.append(button(feedback.phase === 'checking' ? 'Checking status…' : 'Check status', () => { void ctx.approvals.check(request.id); }, { id: `approval-check-${request.id}`, icon: 'refresh', disabled: offline || busy, variant: 'primary' }));
        return actions;
    }
    const decide = (decision: ApprovalDecision, keep?: readonly number[]): void => {
        if (ctx.delivery.connection.kind !== 'ready' || ctx.state.chats.find(chat => chat.id === request.chatId)?.archived)
            return;
        void ctx.approvals.respond(request, decision, keep).then(() => {
            // Never steal focus from a new draft or another conversation on a late response.
            const next = document.getElementById('message-input');
            if (ctx.ui.chatId === request.chatId && document.activeElement === document.body)
                (opensKeyboard(next) ? document.getElementById('main') : next)?.focus({ preventScroll: true });
        });
    };
    actions.append(button('Deny', () => decide('deny'), { id: `approval-deny-${request.id}`, disabled: offline || blocked || busy }));
    if (request.scopes.includes('always'))
        actions.append(button('Allow always', () => decide('always'), { id: `approval-always-${request.id}`, disabled: offline || blocked || busy }));
    if (request.scopes.includes('day'))
        actions.append(button('Allow for 24 hours', () => decide('day'), { id: `approval-day-${request.id}`, disabled: offline || blocked || busy }));
    if (request.scopes.includes('task'))
        actions.append(button('Allow for task', () => decide('task'), { id: `approval-task-${request.id}`, disabled: offline || blocked || busy }));
    if (request.scopes.includes('once')) {
        // A batch keeps what's ticked: all of it as the broker words it, some as how many (WO-055).
        const count = request.items?.length ?? 0;
        const kept = count === 0 ? undefined : [...keptOf(request).kept].sort((a, b) => a - b);
        const some = kept !== undefined && kept.length < count;
        const label = some ? `Keep ${kept.length}` : request.approveLabel ?? 'Allow once';
        actions.append(button(label, () => decide('once', some ? kept : undefined), { id: `approval-once-${request.id}`, disabled: offline || blocked || busy || kept?.length === 0, variant: 'primary' }));
    }
    // They're off while the answer is on its way: the card has the keyboard then.
    for (const action of actions.children)
        action.setAttribute('data-focus-next', `${cardId(request)} message-input main`);
    return actions;
}
/** Composer and history refer to the same adapter request, never duplicated state. */
function dismissButton(ctx: AppContext, id: string): HTMLElement {
    const node = button('Dismiss', () => ctx.approvals.dismiss(id), { variant: 'link', id: `dismiss-approval-${id}` });
    node.dataset['focusNext'] = 'message-input main';
    return node;
}
/** An answer that reached a closed request: what it was, that nothing was decided, and where the record is. */
function unansweredNotices(ctx: AppContext): HTMLElement[] {
    return ctx.approvals.notices(ctx.ui.chatId).map(notice => h('section', { class: 'task-approval-notice', 'data-task-approval-notice': notice.id, role: 'status', 'aria-live': 'polite' }, h('p', { class: 'task-approval-feedback error' }, icon('warning', 14), h('span', {}, h('strong', {}, 'Answer not taken. '), notice.detail, ' Nothing will be done for it.')), h('p', { class: 'task-approval-notice-request' }, notice.title), h('div', { class: 'task-approval-notice-actions' }, button('Approvals history', () => openHistory(ctx), { variant: 'link' }), dismissButton(ctx, notice.id))));
}
/** The least room worth having for the words over the answers, and the height of "More to read", which leaves as much of them in sight from one press to the next: a line, and the shade over it. */
const ROOM = 80, MORE = 32;
/**
 * The dock takes only the room the chat has left, its answers stay at its foot,
 * and the words scroll above them. While there are more of those than can be
 * seen, the foot says so, with a way on for the keyboard as well. Where that
 * would leave the words next to no room, the answers come after them instead,
 * and only the way on stays in sight.
 */
function keepAnswersInSight(dock: HTMLElement, card: HTMLElement, foot: HTMLElement, actions: HTMLElement): void {
    /** What lies over the words, at the foot of what's in sight. */
    const over = (): number => more.offsetHeight + (dock.classList.contains('is-tight') ? 0 : actions.offsetHeight);
    const more = button('More to read', () => { dock.scrollBy({ top: Math.max(MORE, dock.clientHeight - over() - MORE), behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'instant' : 'smooth' }); }, { icon: 'chevron', variant: 'ghost', className: 'task-approval-more', id: 'more-of-task-approval' });
    more.hidden = true;
    foot.prepend(more);
    const look = (): void => {
        const isMore = dock.scrollHeight - dock.scrollTop - dock.clientHeight > 4;
        if (!isMore && document.activeElement === more)
            card.focus({ preventScroll: true });
        more.hidden = !isMore;
        foot.classList.toggle('has-more', isMore);
        // By the way on's height too, there or not: or it would come and go with it.
        dock.classList.toggle('is-tight', dock.scrollHeight > dock.clientHeight + 4 && dock.clientHeight - actions.offsetHeight - MORE < ROOM);
        // What the keyboard goes to among the words isn't left behind it.
        dock.style.setProperty('--approval-over', `${over()}px`);
    };
    dock.addEventListener('scroll', look, { passive: true });
    // Its first look is once it's on the page and laid out.
    if (typeof ResizeObserver !== 'function')
        return;
    const sizes = new ResizeObserver(look);
    sizes.observe(dock);
    sizes.observe(card);
}
export function renderTaskApprovalQueue(ctx: AppContext): HTMLElement | null {
    const notices = unansweredNotices(ctx);
    const pending = ctx.approvals.pending(ctx.ui.chatId);
    if (!pending.length) {
        const last = shown.get(ctx);
        if (last !== undefined)
            last.gone ??= performance.now();
        return notices.length ? h('div', { class: 'task-approval-dock' }, ...notices) : null;
    }
    const selection = selectedIn(ctx);
    const request = pending.find(item => item.id === selection.get(ctx.ui.chatId)) ?? pending[0];
    if (!request)
        return null;
    // It stays until it's answered or closed, or the owner goes to another: one that comes takes no press meant for it.
    selection.set(ctx.ui.chatId, request.id);
    const index = pending.indexOf(request);
    const feedback = ctx.approvals.state(request.id);
    const header = h('header', { class: 'task-approval-heading' }, h('img', { src: avatarSource(ctx), alt: '', width: 28, height: 28 }), h('span', {}, icon('shield', 14), 'Task approval needed'), button('Approvals history', () => openHistory(ctx), { variant: 'link', id: 'open-task-approval-history' }));
    const copy = h('div', { class: 'task-approval-copy' }, h('strong', { id: `approval-title-${request.id}` }, request.title), h('p', {}, request.description));
    const card = h('section', { class: 'task-approval-card', id: cardId(request), 'data-motion': `ask-${request.id}`, tabindex: -1, 'data-focus-next': `${pending.filter(item => item !== request).map(cardId).join(' ')} message-input main`.trim(), 'data-task-approval': request.id, 'aria-labelledby': `approval-title-${request.id}`, 'aria-busy': feedback?.phase === 'submitting' || feedback?.phase === 'checking' }, header, h('div', { class: 'task-approval-request' }, h('span', { class: 'task-approval-icon' }, icon(glyph(request), 20)), copy));
    if (request.fields?.length)
        card.append(reviewFields(request.fields));
    if (request.items?.length) {
        const { kept, added } = keptOf(request);
        card.append(reviewItems(request.items, {
            kept,
            added,
            disabled: feedback?.phase === 'submitting' || feedback?.phase === 'checking',
            choose: (place, keep) => {
                if (keep)
                    kept.add(place);
                else
                    kept.delete(place);
                ctx.render();
            },
        }));
    }
    const details = h('details', { class: 'task-approval-details', id: `approval-details-${request.id}` }, h('summary', { id: `approval-scope-${request.id}` }, 'Review scope', icon('chevron', 12)), h('p', { class: 'task-approval-resource' }, request.resource), h('p', {}, request.detail));
    const previousDetails = document.getElementById(details.id);
    details.open = previousDetails instanceof HTMLDetailsElement && previousDetails.open;
    card.append(details);
    if (feedback)
        card.append(h('p', { class: `task-approval-feedback ${feedback.phase}`, role: 'status', 'aria-live': 'polite' }, icon(feedback.phase === 'submitting' || feedback.phase === 'checking' ? 'refresh' : 'warning', 14), feedback.detail));
    if (ctx.delivery.connection.kind !== 'ready')
        card.append(h('p', { class: 'task-approval-feedback', role: 'status' }, icon('pause', 14), 'Reconnect to decide. Permissions are never queued or automatically approved.'));
    else if (ctx.state.chats.find(chat => chat.id === ctx.ui.chatId)?.archived)
        card.append(h('p', { class: 'task-approval-feedback', role: 'status' }, 'Restore this chat to review its request.'));
    const actions = decisionActions(ctx, request);
    const settled = settledAt(ctx, request, pending.length > 1);
    takeFrom(settled.answers, actions);
    const foot = h('div', { class: 'task-approval-foot' }, actions);
    card.append(foot);
    if (pending.length > 1) {
        const choose = (offset: number): void => {
            const next = pending[(index + offset + pending.length) % pending.length];
            if (next) {
                selection.set(ctx.ui.chatId, next.id);
                ctx.render();
            }
        };
        const previous = iconButton('chevron', 'Previous approval', () => choose(-1), 'previous-approval');
        previous.id = 'previous-task-approval';
        const next = iconButton('chevron', 'Next approval', () => choose(1));
        next.id = 'next-task-approval';
        const pages = h('footer', { class: 'task-approval-pagination' }, h('span', { role: 'status' }, `${index + 1} of ${pending.length} requests · each needs its own decision`), previous, next);
        takeFrom(settled.arrows, pages);
        card.append(pages);
    }
    const dock = h('div', { class: 'task-approval-dock', 'data-scroll': `approval-${request.revision}-${request.id}` }, ...notices, card);
    keepAnswersInSight(dock, card, foot, actions);
    return dock;
}
export function taskApprovalRecord(ctx: AppContext, request: TaskApproval): HTMLElement {
    const feedback = ctx.approvals.state(request.id);
    const meta = request.status === 'pending' && feedback ? feedback.phase === 'submitting' ? 'Saving decision…' : feedback.phase === 'checking' ? 'Checking status…' : feedback.phase === 'unknown' ? 'Decision not confirmed' : 'Decision not saved' : labels[request.status];
    const details = h('details', { class: 'approval-record task-approval-record', 'data-approval': request.id, 'data-motion': `answered-${request.id}`, 'data-outcome': request.status, id: `approval-record-${request.id}` });
    details.append(h('summary', {}, h('span', { class: 'approval-icon' }, icon(glyph(request), 17)), h('span', { class: 'approval-copy' }, h('strong', {}, request.title), h('span', { class: 'approval-description' }, request.description), h('span', { class: 'approval-meta' }, `${meta} · ${request.time}`)), icon('chevron', 12)));
    const report = h('div', { class: 'approval-report' }, request.fields?.length ? reviewFields(request.fields) : null, request.items?.length ? reviewItems(request.items) : null, h('p', { class: 'task-approval-resource' }, request.resource), h('p', {}, request.detail), h('p', {}, request.report));
    if (request.status === 'pending')
        report.append(button('Review in chat', () => {
            selectedIn(ctx).set(request.chatId, request.id);
            ctx.navigate('chat', request.chatId);
            if (innerWidth <= 1100) {
                ctx.ui.contextOpen = false;
                ctx.render();
            }
            document.getElementById(`approval-scope-${request.id}`)?.focus({ preventScroll: true });
        }, { icon: 'chat', id: `review-approval-${request.id}` }));
    if (ctx.state.threads.some(thread => thread.id === request.threadId))
        report.append(button('View task activity', () => ctx.openThread(request.threadId), { variant: 'link', icon: 'list' }));
    if (ctx.state.mode === 'scripted')
        report.append(h('span', { class: 'tiny muted' }, 'Local preview · no external action'));
    details.append(report);
    const previousDetails = document.getElementById(details.id);
    details.open = previousDetails instanceof HTMLDetailsElement && previousDetails.open;
    return details;
}
export function approvalActivitySummary(ctx: AppContext): HTMLElement | null {
    const pending = ctx.approvals.pending();
    const latest = pending[0] ?? ctx.approvals.requests[0];
    if (!latest) {
        const count = domainPendingCount(ctx);
        return count ? h('div', { class: 'approval-activity-summary', role: 'status' }, icon('shield', 17), h('div', {}, h('strong', {}, `${count} approval${count === 1 ? '' : 's'} needed`), h('p', {}, 'Review the pending task request before continuing.')), button('Review', () => openHistory(ctx), { variant: 'link', id: 'activity-review-approvals' })) : null;
    }
    return h('div', { class: 'approval-activity-summary', role: 'status' }, icon('shield', 17), h('div', {}, h('strong', {}, pending.length ? `${pending.length} approval${pending.length === 1 ? '' : 's'} needed` : labels[latest.status]), h('p', {}, latest.title)), button('Review', () => openHistory(ctx), { variant: 'link', id: 'activity-review-approvals' }));
}
