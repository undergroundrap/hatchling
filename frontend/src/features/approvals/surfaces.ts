import { domainPendingCount } from './domain.js';
import type { AppContext } from '../../app/context.js';
import type { IconName } from '../../protocol/models.js';
import type { ApprovalDecision, ApprovalStatus, TaskApproval } from '../../session/task-approvals.js';
import { h, isAtEnd, opensKeyboard, wasLeftAtEnd } from '../../components/dom.js';
import { icon } from '../../components/icons.js';
import { onlyWhenMeant } from '../../components/settled.js';
import { button, iconButton } from '../../components/ui.js';
import { clock, dayWords } from '../../presentation/format.js';
import { avatarSource } from '../context/presence.js';
import { reviewFields, reviewItems } from './fields.js';
import { askToBlock, offersBlock } from './block-site.js';
const labels: Record<ApprovalStatus, string> = { pending: 'Pending approval', 'allowed-once': 'Allowed once', 'allowed-task': 'Allowed for this task', 'allowed-day': 'Allowed for 24 hours', 'allowed-always': 'Always allowed', denied: 'Declined', expired: 'Timed out', cancelled: 'Cancelled', decided: 'Already decided' };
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
/** What the owner ticked or unticked on a card, by the request and the item: through its revisions. */
const chosen = new Map<string, ReadonlyMap<string, boolean>>();
function itemId(request: TaskApproval, place: number): string { return request.origins?.[place]?.id ?? `${request.revision}-${place}`; }
/**
 * The items kept of `request`, a batch, by their places. A card starts with
 * them all. One that wasn't on it from the start, or may not have been, isn't
 * ticked until the owner does that: an answer never keeps a memory that came
 * to a card that was already waiting, unless they chose it.
 */
function keptOf(request: TaskApproval): number[] {
    const choices = chosen.get(request.id);
    return [...(request.items ?? []).keys()].filter(place => choices?.get(itemId(request, place)) ?? (request.origins?.[place]?.arrived ?? 'first') === 'first');
}
function cardId(request: TaskApproval): string { return `task-approval-${request.id}`; }
/** Block for good, on a site's card: quiet, under what the request covers, since it's more than an answer to it (WO-077). */
function blockAction(ctx: AppContext, request: TaskApproval): HTMLElement | null {
    const block = offersBlock(ctx, request);
    if (block === null)
        return null;
    const phase = ctx.approvals.state(request.id)?.phase;
    const undecided = phase === undefined || phase === 'error';
    const archived = ctx.state.chats.find(chat => chat.id === request.chatId)?.archived === true;
    const action = button('Block for good', () => askToBlock(ctx, block), { id: `approval-block-${request.id}`, title: `Block ${block.host} for good`, variant: 'link', disabled: !undecided || archived || ctx.delivery.connection.kind !== 'ready' });
    action.setAttribute('data-focus-next', `${cardId(request)} message-input main`);
    // It names a site, and the next request's may come where this one's was.
    const answers = h('div', {}, action);
    onlyWhenMeant(answers, `block ${request.revision} ${request.id}`);
    return answers;
}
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
        const kept = count === 0 ? undefined : keptOf(request);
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
/** An answer that reached a closed request: what it was, that nothing was decided or that it isn't known, and where the record is. */
function unansweredNotices(ctx: AppContext): HTMLElement[] {
    return ctx.approvals.notices(ctx.ui.chatId).map(notice => {
        const actions = h('div', { class: 'task-approval-notice-actions' }, button('Approvals history', () => openHistory(ctx), { variant: 'link' }), dismissButton(ctx, notice.id));
        onlyWhenMeant(actions, `notice ${notice.id} ${notice.detail}`);
        // Something may have been done for the decision before it: never said that nothing will be.
        const [lead, after] = notice.isDecided ? ['Already decided. ', notice.known === undefined ? ' How isn’t known here: look at what was done before you ask again.' : ` What counts is: ${labels[notice.known]}.`]
            : notice.isUnconfirmed ? ['Answer not confirmed. ', ''] : ['Answer not taken. ', ' Nothing will be done for it.'];
        return h('section', { class: 'task-approval-notice', 'data-task-approval-notice': notice.id, role: 'status', 'aria-live': 'polite' }, h('p', { class: 'task-approval-feedback error' }, icon('warning', 14), h('span', {}, h('strong', {}, lead), notice.detail, after)), h('p', { class: 'task-approval-notice-request' }, notice.title), actions);
    });
}
/** The least room worth having for the words over the answers, and that of "More to read", which leaves as much of them in sight from one press to the next: a line, and the shade over it. */
const ROOM = 80, MORE = 32;
/**
 * The dock takes only the room the chat has left, its answers stay at its foot,
 * and the words scroll above them. While there are more of those than can be
 * seen, the foot says so, with a way on for the keyboard as well. Where that
 * would leave the words next to no room, the answers come after them instead,
 * and only the way on stays in sight. Its room is left empty at the end, so
 * that pressing it on to there never ends on an answer.
 *
 * Read to its end, where its answers are, it stays there as the chat's room
 * changes, as when the agent starts to work or stops (#1424). A card that gets
 * longer in the same room was opened by the owner's own hand: what they pressed
 * stays where it is, and that's no longer the end.
 */
function keepAnswersInSight(dock: HTMLElement, card: HTMLElement, foot: HTMLElement): void {
    // The answers, and the arrows to the other requests under them.
    const parts = [...foot.children].filter(part => part instanceof HTMLElement);
    const height = (): number => parts.reduce((sum, part) => sum + part.offsetHeight, 0);
    /** What lies over the words, at the foot of what's in sight. */
    const over = (): number => (dock.classList.contains('is-tight') ? more : foot).offsetHeight;
    const goOn = (): void => {
        const seen = dock.scrollTop + dock.clientHeight, end = dock.scrollHeight;
        let next = Math.min(end, seen + Math.max(MORE, dock.clientHeight - over() - MORE));
        // Where the answers come after the words, it stops before them, and then goes past them: never with one where it stands itself.
        const answers = dock.scrollTop + (parts[0]?.getBoundingClientRect().top ?? 0) - dock.getBoundingClientRect().top;
        if (dock.classList.contains('is-tight') && next > answers)
            next = seen < answers - 4 ? answers : end;
        dock.scrollTo({ top: next - dock.clientHeight, behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'instant' : 'smooth' });
    };
    const more = button('More to read', goOn, { icon: 'chevron', variant: 'ghost', className: 'task-approval-more', id: 'more-of-task-approval' });
    // As it was, until it's laid out: a place near the end is one only with the room it had there.
    const before = document.querySelector<HTMLElement>('.task-approval-dock'), wasLaid = before?.dataset['scroll'] === dock.dataset['scroll'];
    more.hidden = !(wasLaid && before?.querySelector('.has-room'));
    for (const name of ['has-room', 'has-more'])
        foot.classList.toggle(name, wasLaid && Boolean(before?.querySelector(`.${name}`)));
    dock.classList.toggle('is-tight', wasLaid && Boolean(before?.classList.contains('is-tight')));
    foot.prepend(more);
    let ended = false;
    const toEnd = (): void => {
        if (ended && !isAtEnd(dock))
            dock.scrollTop = dock.scrollHeight;
    };
    const look = (): void => {
        ended = wasLeftAtEnd(dock);
        toEnd();
        const isMore = dock.scrollHeight - dock.scrollTop - dock.clientHeight > 4;
        if (!isMore && document.activeElement === more)
            card.focus({ preventScroll: true });
        const hasRoom = dock.scrollHeight > dock.clientHeight + 4;
        more.hidden = !hasRoom;
        foot.classList.toggle('has-room', hasRoom);
        foot.classList.toggle('has-more', isMore);
        // By the way on's height too, there or not: or it would come and go with it.
        dock.classList.toggle('is-tight', dock.scrollHeight > dock.clientHeight + 4 && dock.clientHeight - height() - MORE < ROOM);
        // What the keyboard goes to among the words isn't left behind it.
        dock.style.setProperty('--approval-over', `${over()}px`);
        // A scroll bar that takes room takes it from beside the words, not from them: they'd be set anew, and the answers move.
        dock.style.setProperty('--approval-bar', `${dock.offsetWidth - dock.clientWidth}px`);
        // The answers may have moved under the words, which makes it longer.
        toEnd();
    };
    // A scroll may be the browser's own, with less room or more: it's looked at like any other change.
    dock.addEventListener('scroll', look, { passive: true });
    // What Tab goes to behind the answers comes out over them: a browser can take it for in sight, as it's in the dock.
    dock.addEventListener('keyup', event => {
        const to = event.target;
        if (event.key !== 'Tab' || !(to instanceof HTMLElement) || to === card || foot.contains(to))
            return;
        const behind = to.getBoundingClientRect().bottom - (dock.getBoundingClientRect().bottom - over());
        if (behind > 0)
            dock.scrollTop += behind + 8;
    });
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
    if (!pending.length)
        return notices.length ? h('div', { class: 'task-approval-dock' }, ...notices) : null;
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
        card.append(reviewItems(request.items, {
            kept: new Set(keptOf(request)),
            origins: request.origins,
            disabled: feedback?.phase === 'submitting' || feedback?.phase === 'checking',
            choose: (place, keep) => {
                chosen.set(request.id, new Map(chosen.get(request.id)).set(itemId(request, place), keep));
                ctx.render();
            },
        }));
    }
    const details = h('details', { class: 'task-approval-details', id: `approval-details-${request.id}` }, h('summary', { id: `approval-scope-${request.id}` }, 'Review scope', icon('chevron', 12)), h('p', { class: 'task-approval-resource' }, waits(request)), h('p', {}, request.detail), blockAction(ctx, request));
    const previousDetails = document.getElementById(details.id);
    details.open = previousDetails instanceof HTMLDetailsElement && previousDetails.open;
    card.append(details);
    const doubt = feedback?.isUnrecorded ? null : doubts(request);
    if (doubt !== null)
        card.append(h('p', { class: 'task-approval-feedback', role: 'status' }, icon('warning', 14), doubt));
    if (feedback)
        card.append(h('p', { class: `task-approval-feedback ${feedback.phase}`, role: 'status', 'aria-live': 'polite' }, icon(feedback.phase === 'submitting' || feedback.phase === 'checking' ? 'refresh' : 'warning', 14), feedback.detail));
    if (ctx.delivery.connection.kind !== 'ready')
        card.append(h('p', { class: 'task-approval-feedback', role: 'status' }, icon('pause', 14), 'Reconnect to decide. Permissions are never queued or automatically approved.'));
    else if (ctx.state.chats.find(chat => chat.id === ctx.ui.chatId)?.archived)
        card.append(h('p', { class: 'task-approval-feedback', role: 'status' }, 'Restore this chat to review its request.'));
    const actions = decisionActions(ctx, request);
    onlyWhenMeant(actions, `approval ${request.revision} ${request.id}`);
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
        // From one to the next they stay, and are pressed as fast as the owner likes.
        onlyWhenMeant(pages, 'approval arrows');
        foot.append(pages);
    }
    const dock = h('div', { class: 'task-approval-dock', 'data-scroll': `approval-${request.revision}-${request.id}`, 'data-keeps-end': '' }, ...notices, card);
    keepAnswersInSight(dock, card, foot);
    return dock;
}
/** Why `request` may not wait any more, though it's still here: nothing, for one that does as far as anybody knows. */
export function doubts(request: TaskApproval): string | null {
    if (request.status !== 'pending' || request.doubt === undefined)
        return null;
    return request.doubt === 'late'
        ? 'Its time seems to have run out, so Hatchling may have closed it.'
        : 'Hatchling may no longer have this request. If so, your answer changes nothing.';
}
/** How long `request` waits, in the words of the day `now`: one asked yesterday isn't still said to wait until tomorrow. */
export function waits(request: TaskApproval, now = new Date()): string {
    const until = new Date(request.waitsUntil ?? '');
    return Number.isNaN(until.getTime()) ? request.resource : `This request ${request.doubt === 'late' || until <= now ? 'waited' : 'waits'} for your answer until ${dayWords(until, now)} at ${clock(until)}.`;
}
/** Takes the owner to the card of `request` in its chat, which is where it's answered: that one, whichever of several was up. */
export function reviewInChat(ctx: AppContext, request: TaskApproval): void {
    selectedIn(ctx).set(request.chatId, request.id);
    ctx.navigate('chat', request.chatId);
    if (innerWidth <= 1100) {
        ctx.ui.contextOpen = false;
        ctx.render();
    }
    document.getElementById(`approval-scope-${request.id}`)?.focus({ preventScroll: true });
}
export function taskApprovalRecord(ctx: AppContext, request: TaskApproval): HTMLElement {
    const feedback = ctx.approvals.state(request.id);
    const meta = request.status === 'pending' && feedback ? feedback.phase === 'submitting' ? 'Saving decision…' : feedback.phase === 'checking' ? 'Checking status…' : feedback.phase === 'unknown' ? 'Decision not confirmed' : 'Decision not saved' : labels[request.status];
    const details = h('details', { class: 'approval-record task-approval-record', 'data-approval': request.id, 'data-motion': `answered-${request.id}`, 'data-outcome': request.status, id: `approval-record-${request.id}` });
    details.append(h('summary', {}, h('span', { class: 'approval-icon' }, icon(glyph(request), 17)), h('span', { class: 'approval-copy' }, h('strong', {}, request.title), h('span', { class: 'approval-description' }, request.description), h('span', { class: 'approval-meta' }, `${meta} · ${request.time}`)), icon('chevron', 12)));
    const report = h('div', { class: 'approval-report' }, request.fields?.length ? reviewFields(request.fields) : null, request.items?.length ? reviewItems(request.items) : null, h('p', { class: 'task-approval-resource' }, waits(request)), h('p', {}, request.detail), h('p', {}, request.report));
    if (request.status === 'pending')
        report.append(button('Review in chat', () => reviewInChat(ctx, request), { icon: 'chat', id: `review-approval-${request.id}` }));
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
