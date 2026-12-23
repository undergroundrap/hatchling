import type { AppContext } from '../../app/context.js';
import type { DeepReadonly, Goal, GoalCategory, IconName } from '../../protocol/models.js';
import { listStanding } from '../connection/standing.js';
import { h, valueOf } from '../../components/dom.js';
import { icon } from '../../components/icons.js';
import { button, emptyState, field, menu, pill, selectField, textareaField } from '../../components/ui.js';
const categories: readonly {
    name: GoalCategory;
    label: string;
    icon: IconName;
}[] = [
    { name: 'Health & fitness', label: 'Health', icon: 'heart' },
    { name: 'Relationships', label: 'Relationships', icon: 'people' },
    { name: 'Money', label: 'Finance', icon: 'currency' },
    { name: 'Career', label: 'Career', icon: 'briefcase' },
    { name: 'Interests', label: 'Interests', icon: 'palette' },
    { name: 'Productivity', label: 'Productivity', icon: 'laptop' },
    { name: 'Something else', label: 'Something else', icon: 'goal' },
];
/** What the part of life `name` is called, wherever it's shown. */
function labelOf(name: GoalCategory): string {
    return categories.find((category) => category.name === name)?.label ?? name;
}
/** The part of life one of the owner's own goals is for, on its row; none for one that is for something else. */
function goalKind(goal: DeepReadonly<Goal>): HTMLElement | null {
    const kind = categories.find((category) => category.name === goal.category);
    return goal.kind !== 'user' || kind === undefined || kind.name === 'Something else' ? null : h('span', { class: 'goal-kind' }, icon(kind.icon, 15), h('span', {}, kind.label));
}
export function renderGoals(ctx: AppContext): HTMLElement {
    // Connected to Hatchling, the goals are the broker's: set and changed
    // here, and read by the agent; no sample goals.
    const live = ctx.state.mode === 'live';
    const listed = live ? ctx.goals?.listed() ?? 'read' : 'read';
    const options = menu('Goal options', live ? [
        { label: 'New goal', icon: 'plus', action: () => createGoal(ctx) },
        { label: ctx.ui.goalFilter === 'active' ? 'Closed goals' : 'Active goals', icon: 'check', action: () => { ctx.ui.goalFilter = ctx.ui.goalFilter === 'active' ? 'closed' : 'active'; ctx.render(); } },
    ] : [
        { label: 'New goal', icon: 'plus', action: () => createGoal(ctx) },
        { label: ctx.ui.goalFilter === 'active' ? 'Closed goals' : 'Active goals', icon: 'check', action: () => { ctx.ui.goalFilter = ctx.ui.goalFilter === 'active' ? 'closed' : 'active'; ctx.render(); } },
        { label: ctx.ui.goalExamples ? 'Hide demonstration goals' : 'Show demonstration goals', icon: 'play', action: () => { ctx.ui.goalExamples = !ctx.ui.goalExamples; ctx.render(); } },
        { label: 'About this workspace', icon: 'help', action: () => { ctx.dialogs.open('Sample workspace', h('p', {}, 'The initial tracking rows are synthetic examples, not your current tasks or project results. New goals and lifecycle changes are local to the scripted adapter.')); } },
    ]);
    const page = h('div', { class: 'page goals-page', 'data-scroll': 'goals' }, h('header', { class: 'page-header' }, h('h1', {}, ctx.ui.goalFilter === 'closed' ? 'Closed goals' : 'Goals'), listed === 'off' ? null : options));
    const port = ctx.goals;
    // A list that wasn't read is said to be, never "no goals": those last read stay.
    const standing = port === undefined || listed === 'off' ? null : listStanding(ctx, { name: 'goals', listed, shown: ctx.state.goals.length > 0, kind: 'ideas', again: () => port.opened().then(() => port.listed() !== 'failed'), detail: ctx.state.goals.length ? 'These are the goals it last read.' : 'What you’ve set isn’t shown until it can be read.' });
    if (standing !== null)
        page.append(standing);
    const goals = ctx.state.goals.filter((goal) => (!goal.sampleOnly || ctx.ui.goalExamples) && (goal.status === 'closed') === (ctx.ui.goalFilter === 'closed'));
    for (const kind of ['user', 'tracking'] as const) {
        const matches = goals.filter((goal) => goal.kind === kind);
        if (!matches.length)
            continue;
        const group = h('section', { class: 'goal-group', 'aria-label': kind === 'tracking' ? 'Tracking' : 'Your goals' }, h('h2', { class: 'tracking-heading', 'data-motion': `goals-${kind}` }, h('span', { class: 'tracking-status', 'aria-hidden': 'true' }), kind === 'tracking' ? 'Tracking' : 'Your goals'));
        group.append(...matches.map((goal) => goalRow(ctx, goal)));
        page.append(group);
    }
    if (listed === 'off') {
        page.append(emptyState('goal', 'Hatchling keeps no goals on this install.'));
        return page;
    }
    const known = listed === 'read';
    if (known && !goals.length && ctx.ui.goalFilter === 'closed')
        page.append(emptyState('goal', 'No closed goals yet.'));
    if (live && known && ctx.ui.goalFilter === 'active' && !goals.length) {
        // Not "yet" when some are closed: they're kept, in Closed goals.
        const closed = ctx.state.goals.some((goal) => goal.status === 'closed');
        page.append(emptyState('goal', closed ? 'No open goals.' : 'No goals yet.', closed ? 'The ones you closed are in Closed goals, from the menu. Set a new one below.' : 'Set one below: what you’re working toward, in a line. Your feed and your ideas draw on your goals.'));
    }
    if (ctx.ui.goalFilter === 'active') {
        const row = (label: string, symbol: IconName, action: () => void): HTMLElement => {
            const node = button(label, action, { icon: symbol, variant: 'ghost', className: 'goal-category' });
            node.append(icon('chevron', 16));
            return node;
        };
        page.append(h('section', { class: 'goal-categories', 'data-motion': 'goals-new', 'aria-label': 'Create a goal' }, h('h2', {}, 'Create a goal'), ...categories.map((category) => row(category.label, category.icon, () => createGoal(ctx, category.name)))));
    }
    return page;
}
function goalRow(ctx: AppContext, goal: DeepReadonly<Goal>): HTMLElement {
    // Connected to Hatchling a closed goal stays closed.
    const final = ctx.state.mode === 'live' && goal.status === 'closed';
    const checkbox = h('input', { type: 'checkbox', class: 'goal-checkbox', checked: goal.status === 'closed', disabled: final, 'aria-label': final ? `${goal.title}: closed` : `${goal.status === 'closed' ? 'Reopen' : 'Close'} ${goal.title}` });
    checkbox.addEventListener('change', () => {
        // Closing is consequential; keep its old state until the confirmation commits.
        checkbox.checked = goal.status === 'closed';
        lifecycle(ctx, goal);
    });
    const main = button(goal.title, () => openGoal(ctx, goal.id), { variant: 'ghost', className: 'row-title-button' });
    const pulse = h('p', { class: 'goal-pulse', 'data-pulse-kind': goal.pulseKind }, goal.pulse);
    return h('article', { class: 'goal-row', 'data-goal': goal.id, 'data-motion': `goal-${goal.id}` }, checkbox, h('div', { class: 'row-copy' }, main, pulse), goalKind(goal), goal.attention ? h('span', { class: 'goal-attention', role: 'img', title: 'Needs your attention', 'aria-label': 'Needs your attention' }, icon('warning', 16)) : null);
}
function lifecycle(ctx: AppContext, goal: DeepReadonly<Goal>): void {
    const port = ctx.goals;
    if (ctx.state.mode === 'live' && port !== undefined) {
        if (goal.status === 'closed')
            return;
        // Closing is final in Hatchling: ask how it ended, and say it stays.
        const body = h('div', { class: 'stack' }, h('p', {}, 'Did you reach it, or are you setting it aside? Either way it stays in Closed goals, and can’t be reopened.'));
        const ref = ctx.dialogs.open(`Close “${goal.title}”`, body, 'confirm-dialog');
        const close = (achieved: boolean): void => {
            ref.close();
            void port.close(goal.id, achieved).then((result) => { ctx.toast(result.message, !result.ok); });
        };
        body.append(h('div', { class: 'action-row' }, button('Set it aside', () => close(false)), button('I reached it', () => close(true), { variant: 'primary' })));
        return;
    }
    if (goal.status === 'closed') {
        void ctx.run({ type: 'goal.reopen', id: goal.id });
        return;
    }
    ctx.dialogs.confirm('Close this responsibility?', 'This stops its monitoring and disables any goal-owned scheduled work. You can reopen it later.', () => { void ctx.run({ type: 'goal.close', id: goal.id }); }, { label: 'Close responsibility' });
}
export function openGoal(ctx: AppContext, id: string): void {
    const goal = ctx.state.goals.find((item) => item.id === id);
    if (!goal)
        return;
    const body = h('div', { class: 'goal-detail stack' }, h('div', { class: 'metadata' }, pill(goal.kind === 'user' ? 'Your goal' : 'Assistant tracking'), goal.kind === 'user' ? pill(labelOf(goal.category)) : null), h('p', {}, goal.description), goal.pulse === goal.description ? null : h('div', { class: 'notice' }, icon(goal.attention ? 'warning' : 'check', 20), goal.pulse));
    const ref = ctx.dialogs.open(goal.title, body);
    body.append(h('h3', {}, 'Activity timeline'), h('ol', { class: 'timeline' }, ...goal.timeline.map((entry) => h('li', {}, h('time', {}, entry.date), h('p', {}, entry.text)))));
    const jobs = ctx.state.jobs.filter((job) => job.goalId === id);
    if (jobs.length)
        body.append(h('h3', {}, 'Scheduled work'), ...jobs.map((job) => button(`${job.title} · ${job.schedule}`, () => { ref.close(); ctx.navigate('schedule'); }, { icon: 'clock', variant: 'ghost' })));
    if (ctx.state.mode === 'live') {
        if (goal.status === 'open')
            body.append(h('div', { class: 'action-row' }, button('Edit details', () => { ref.close(); editGoal(ctx, goal); }, { icon: 'edit' }), button('Close', () => { ref.close(); lifecycle(ctx, goal); }, { icon: 'check' })));
        return;
    }
    body.append(h('div', { class: 'action-row' }, button('Edit details', () => { ref.close(); editGoal(ctx, goal); }, { icon: 'edit' }), button(goal.status === 'closed' ? 'Reopen' : 'Close responsibility', () => { ref.close(); lifecycle(ctx, goal); }, { icon: 'check' })));
}
function editGoal(ctx: AppContext, goal: DeepReadonly<Goal>): void {
    // Connected to Hatchling a goal has no due date to keep.
    const due = ctx.state.mode === 'live' ? null : field('Due date · optional', 'due', goal.due ?? '', { type: 'date' });
    // Its part of life can change there: the demo's command has no place for one.
    const port = ctx.state.mode === 'live' ? ctx.goals : undefined;
    const part = port === undefined ? null : selectField('Part of life', 'category', categories.map(({ name, label }) => ({ value: name, label })), goal.category);
    const form = h('form', { class: 'stack' }, field('Title', 'title', goal.title, { required: true }), textareaField('Description', 'description', goal.description), part, due, h('button', { class: 'button primary', type: 'submit' }, 'Save changes'));
    const ref = ctx.dialogs.open('Edit goal', form);
    form.addEventListener('submit', (event) => {
        event.preventDefault();
        if (port !== undefined) {
            // Left as it was, it isn't sent: another device may have changed it since.
            const chosen = categories.find((category) => category.name === valueOf(form, 'category') && category.name !== goal.category)?.name;
            void port.update(goal.id, valueOf(form, 'title'), valueOf(form, 'description'), chosen).then((result) => {
                ctx.toast(result.message, !result.ok);
                if (result.ok)
                    ref.close();
            });
            return;
        }
        void ctx.run({ type: 'goal.update', id: goal.id, title: valueOf(form, 'title'), description: valueOf(form, 'description'), due: due === null ? '' : valueOf(form, 'due') }).then((result) => {
            if (result.ok)
                ref.close();
        });
    });
}
function createGoal(ctx: AppContext, initialCategory?: GoalCategory): void {
    const body = h('div', { class: 'goal-wizard' });
    const ref = ctx.dialogs.open('A little direction', body);
    // Connected to Hatchling a goal keeps no due date (#1383), so it's asked
    // for none: the second answer sets it.
    let category: GoalCategory = initialCategory ?? 'Interests';
    let title = '';
    let description = '';
    let step = initialCategory ? 1 : 0;
    const last = ctx.state.mode === 'live' ? 2 : 3;
    const render = (isBack = false): void => {
        body.replaceChildren(h('p', { class: 'eyebrow' }, step === 0 ? 'START WITH WHAT MATTERS' : labelOf(category)));
        if (step === 0) {
            const parts = categories.map((item) => button(item.label, () => { category = item.name; step = 1; render(); }, { icon: item.icon }));
            body.append(h('h3', {}, 'Which part of life is this for?'), h('div', { class: 'category-picker' }, ...parts));
            // Back here, the keyboard is on the part that was chosen: Back went with its question.
            if (isBack)
                parts[categories.findIndex((item) => item.name === category)]?.focus();
            return;
        }
        const question = step === 1 ? 'What would you like to work toward?' : step === 2 ? 'What would a useful result look like?' : 'Is there a date you’re working toward?';
        const answered = step === 2 ? textareaField('Your answer', 'answer', description, 4) : field(step === 3 ? 'Optional due date' : 'Your answer', 'answer', step === 1 ? title : '', { type: step === 3 ? 'date' : 'text', required: step === 1 });
        // Who hears the page is told the question with the field that has the keyboard.
        answered.querySelector('span')?.setAttribute('id', 'goal-answer');
        answered.querySelector('input,textarea')?.setAttribute('aria-labelledby', 'goal-question goal-answer');
        const form = h('form', { class: 'stack' }, h('h3', { id: 'goal-question' }, question), answered, h('div', { class: 'action-row' }, button('Back', () => { step--; render(true); }), h('button', { class: 'button primary', type: 'submit' }, step === last ? 'Create goal' : 'Continue')));
        if (step === 3)
            form.append(h('p', { class: 'muted text-small' }, 'No reminder or recurring job will be created unless you approve it separately.'));
        form.addEventListener('submit', (event) => {
            event.preventDefault();
            const answer = valueOf(form, 'answer');
            if (step === 1) {
                title = answer;
                step++;
                render();
            }
            else if (step === 2 && last === 3) {
                description = answer;
                step++;
                render();
            }
            else if (step === 2)
                void ctx.run({ type: 'goal.create', title, description: answer, category, due: '' }).then((result) => {
                    if (result.ok)
                        ref.close();
                });
            else
                void ctx.run({ type: 'goal.create', title, description, category, due: answer }).then((result) => {
                    if (result.ok)
                        ref.close();
                });
        });
        body.append(form);
        body.querySelector<HTMLInputElement | HTMLTextAreaElement>('input,textarea')?.focus();
    };
    render();
}
