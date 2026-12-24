// Settings' Usage, connected to Hatchling: what the model really did, as the
// broker counted it, against the limits the owner set. Today and this month are
// meters when a limit is set; each of the last seven days is a bar, scaled to the
// busiest; the week's total is written out, and each model's share. What paid
// calls cost is written beside their tokens, and against a spend limit when one
// is set. The limits form sets all four at once. Limits, or a count, that
// couldn't be read are said first: Hatchling holds calls back for them.
import type { AppContext } from '../../app/context.js';
import { h, valueOf } from '../../components/dom.js';
import { button, field } from '../../components/ui.js';
import type { ContextUse, Usage, UsageDay, UsageLimits, UsageModel, UsagePort, UsageState } from '../../session/usage.js';
import { NOT_READ } from './general-standing.js';
import type { Unapplied } from './choice.js';
import type { SettingsNavigation } from './settings-navigation.js';
const COMPACT = new Intl.NumberFormat('en', { notation: 'compact', maximumFractionDigits: 1 });
/** `n` tokens or calls, short: 48.2K, 1.3M. */
/** The least of a model on the CPU worth telling the owner of: under it, the slowdown can’t be felt. */
const FELT_ON_CPU = 100000000;
/** What the last answer's fit says the owner should know: the model partly on the CPU, or the computer low on memory. */
export function fitNote(context: ContextUse): string | null {
    const notes: string[] = [];
    if (context.onCpu !== null && context.onCpu >= FELT_ON_CPU)
        notes.push(`Part of the model (${(context.onCpu / 1e9).toFixed(1)} GB) ran on the CPU, so answers are slower. Something else may be using the GPU’s memory, or the model’s window is large for it.`);
    if (context.memoryLow)
        notes.push('This computer was low on memory: closing other programs keeps Hatchling quick.');
    return notes.length > 0 ? notes.join(' ') : null;
}
export function compact(n: number): string {
    return COMPACT.format(n);
}
const plural = (n: number, one: string, many: string): string => `${compact(n)} ${n === 1 ? one : many}`;
const tokensOf = (day: {
    readonly inputTokens: number;
    readonly outputTokens: number;
}): number => day.inputTokens + day.outputTokens;
/**
 * A cost kept in millionths of a dollar, in dollars and cents: rounded up, so
 * it never says less than was spent; under a cent says so.
 */
export function dollars(microUsd: number): string {
    if (microUsd <= 0)
        return '$0.00';
    if (microUsd < 10000)
        return 'under $0.01';
    const cents = Math.ceil(microUsd / 10000);
    return `$${(cents / 100).toLocaleString('en', { minimumFractionDigits: 2, maximumFractionDigits: 2 })}`;
}
/** The day `date` (`YYYY-MM-DD`) as a short weekday, read at noon so no clock change moves it. */
export function weekday(date: string): string {
    const at = new Date(`${date}T12:00:00`);
    return Number.isNaN(at.getTime()) ? date : at.toLocaleDateString('en', { weekday: 'short' });
}
/** How much of what was read came from the model server's cache, as a percentage rounded down; `null` when its server said none did. */
export function cachedShare(read: {
    readonly inputTokens: number;
    readonly cachedTokens: number;
}): string | null {
    if (read.cachedTokens <= 0 || read.inputTokens <= 0)
        return null;
    const percent = Math.floor((Math.min(read.cachedTokens, read.inputTokens) / read.inputTokens) * 100);
    return percent === 0 ? 'under 1%' : `${percent}%`;
}
/** One line of what a span of days added up to. */
export function summary(days: readonly UsageDay[]): string {
    const total = days.reduce((sum, day) => ({ calls: sum.calls + day.calls, inputTokens: sum.inputTokens + day.inputTokens, outputTokens: sum.outputTokens + day.outputTokens, unreported: sum.unreported + day.unreported, cachedTokens: sum.cachedTokens + day.cachedTokens, costMicroUsd: sum.costMicroUsd + day.costMicroUsd }), { calls: 0, inputTokens: 0, outputTokens: 0, unreported: 0, cachedTokens: 0, costMicroUsd: 0 });
    if (total.calls === 0)
        return 'No model calls.';
    const cached = cachedShare(total);
    const cost = total.costMicroUsd > 0 ? ` · ${dollars(total.costMicroUsd)}` : '';
    const unreported = total.unreported ? ` · ${plural(total.unreported, 'call', 'calls')} didn’t report usage` : '';
    return `${plural(total.calls, 'model call', 'model calls')} · ${compact(total.inputTokens)} read${cached === null ? '' : ` (${cached} from cache)`} · ${compact(total.outputTokens)} written${cost}${unreported}`;
}
/** The most a limit may be, as the broker keeps it. */
const MAX_LIMIT = 1e15;
const SUFFIXES: Readonly<Record<string, number>> = { '': 1, k: 1e3, m: 1e6, b: 1e9 };
/**
 * A limit as the owner wrote it: `null` for none (left empty), `undefined` for
 * what isn't one. Thousands may be set apart, and K, M or B multiply.
 */
export function parseTokens(text: string): number | null | undefined {
    const written = text.trim().toLowerCase().replace(/[,_\s]/g, '');
    if (written === '')
        return null;
    const match = /^(\d+(?:\.\d+)?)([kmb]?)$/.exec(written);
    const tokens = match ? Math.round(Number(match[1]) * (SUFFIXES[match[2] ?? ''] ?? 1)) : NaN;
    return Number.isSafeInteger(tokens) && tokens >= 1 && tokens <= MAX_LIMIT ? tokens : undefined;
}
/** A limit as the form shows it: short when it's whole, `''` for none. */
export function tokensText(limit: number | null): string {
    if (limit === null)
        return '';
    for (const [suffix, size] of [['B', 1e9], ['M', 1e6], ['K', 1e3]] as const) {
        if (limit >= size && limit % size === 0)
            return `${limit / size}${suffix}`;
    }
    return String(limit);
}
/** The most a spend limit may be, in millionths of a dollar: a billion dollars, as the broker keeps it. */
const MAX_SPEND = 1e15;
/**
 * A spend limit as the owner wrote it, in dollars, to millionths of a dollar:
 * `null` for none (left empty), `undefined` for what isn't one. A dollar sign
 * is read past, and commas only between thousands: `12,50` is no limit of
 * $1,250, so it isn't read as one. 0 allows no paid call.
 */
export function parseDollars(text: string): number | null | undefined {
    const written = text.trim();
    if (written === '')
        return null;
    const match = /^\$?(\d{1,3}(?:,\d{3})+|\d+)(?:\.(\d{1,6}))?$/.exec(written);
    if (!match)
        return undefined;
    const micro = Number((match[1] ?? '').replace(/,/g, '')) * 1e6 + Number((match[2] ?? '').padEnd(6, '0'));
    return Number.isSafeInteger(micro) && micro <= MAX_SPEND ? micro : undefined;
}
/** A spend limit as the form shows it, in dollars: whole dollars plain, cents when it has them, `''` for none. */
export function dollarsText(limit: number | null): string {
    if (limit === null)
        return '';
    const whole = Math.floor(limit / 1e6);
    const fraction = limit % 1e6;
    if (fraction === 0)
        return String(whole);
    const digits = String(fraction).padStart(6, '0').replace(/0+$/, '');
    return `${whole}.${digits.padEnd(2, '0')}`;
}
/** A spend limit as the owner reads it: `$100`, `$5,000`, or `$12.50`. */
function limitDollars(limit: number): string {
    const [whole, fraction] = dollarsText(limit).split('.');
    return `$${Number(whole).toLocaleString('en')}${fraction === undefined ? '' : `.${fraction}`}`;
}
/** The month `YYYY-MM` by name, read mid-month so no clock moves it. */
export function monthName(month: string): string {
    const at = new Date(`${month}-15T12:00:00`);
    return Number.isNaN(at.getTime()) ? 'This month' : at.toLocaleDateString('en', { month: 'long' });
}
/** What a meter shows in place of what was used, when it couldn't be read (#1022). */
const UNREAD = 'couldn’t be read';
/** No limit at all: what the form shows for limits that couldn't be read. */
const NO_LIMITS: UsageLimits = { daily: null, monthly: null, dailySpend: null, monthlySpend: null };
/**
 * A span's tokens, and against its limit when one is set: a meter that says
 * when it turns. When what was spent couldn't be read it says so, with the
 * limit, and draws no meter. `brief` leaves out when a limit turns until it's
 * reached.
 */
function spanMeter(label: string, spent: number, limit: number | null, turns: string, detail: string | null, unread: boolean, brief: boolean): HTMLElement {
    if (unread) {
        const used = limit === null ? UNREAD : `${UNREAD} · limit ${compact(limit)} tokens`;
        return h('div', { class: 'usage-meter' }, h('div', { class: 'split-row' }, h('span', {}, label), h('span', { class: 'quota-used' }, used)), ...(detail === null ? [] : [h('p', {}, detail)]));
    }
    const used = limit === null ? plural(spent, 'token', 'tokens') : `${compact(spent)} of ${compact(limit)} tokens`;
    const meter = h('div', { class: 'usage-meter' }, h('div', { class: 'split-row' }, h('span', {}, label), h('span', { class: 'quota-used' }, used)));
    if (detail !== null)
        meter.append(h('p', {}, detail));
    if (limit !== null) {
        const reached = spent >= limit;
        meter.classList.toggle('reached', reached);
        meter.append(h('meter', { min: 0, max: limit, value: Math.min(spent, limit), 'aria-label': `${label}: ${used}` }));
        if (reached || !brief)
            meter.append(h('p', { role: reached ? 'status' : undefined }, reached ? `Limit reached. Hatchling won’t call the model until ${turns}, unless you raise it.` : `The limit turns ${turns === 'midnight' ? 'at midnight' : 'on the 1st'}.`));
    }
    return meter;
}
/**
 * What a spend meter says of `spent` against `limit`, both in millionths of a
 * dollar, in a span that turns at `turns` (`midnight` or `the 1st`): how much
 * of it, whether it's reached, and what that means.
 */
export function spendWords(spent: number, limit: number, turns: string): {
    readonly used: string;
    readonly reached: boolean;
    readonly said: string;
} {
    const reached = spent >= limit;
    const said = limit === 0
        ? 'A spend limit of $0: Hatchling makes no paid model calls.'
        : reached
            ? `Spend limit reached. Hatchling won’t call a paid model until ${turns}, unless you raise it.`
            : `The limit turns ${turns === 'midnight' ? 'at midnight' : 'on the 1st'}.`;
    return { used: `${dollars(spent)} of ${limitDollars(limit)}`, reached, said };
}
/** What paid calls cost in a span, against its spend limit: a meter that says when it turns, or that what was spent couldn't be read. */
function spendMeter(label: string, spent: number, limit: number, turns: string, unread: boolean, brief: boolean): HTMLElement {
    if (unread)
        return h('div', { class: 'usage-meter' }, h('div', { class: 'split-row' }, h('span', {}, label), h('span', { class: 'quota-used' }, `${UNREAD} · limit ${limitDollars(limit)}`)));
    const { used, reached, said } = spendWords(spent, limit, turns);
    const meter = h('div', { class: 'usage-meter' }, h('div', { class: 'split-row' }, h('span', {}, label), h('span', { class: 'quota-used' }, used)));
    meter.classList.toggle('reached', reached);
    // Reached reads full, $0 too.
    const most = Math.max(limit, 1);
    meter.append(h('meter', { min: 0, max: most, value: reached ? most : spent, 'aria-label': `${label}: ${used}` }));
    if (reached || !brief)
        meter.append(h('p', { role: reached ? 'status' : undefined }, said));
    return meter;
}
/** What the owner is told of limits, or a count toward them, that couldn't be read (#1022). */
export function unreadNote(usage: Usage): string | null {
    const notes: string[] = [];
    if (usage.limitsUnread)
        notes.push('Your limits couldn’t be read, so Hatchling makes no model call until they can: its log says why. Saving limits sets all four as you write them, and one left empty is no limit.');
    if (usage.spentUnread)
        notes.push('What’s been counted this month couldn’t all be read, so what’s used toward your limits isn’t shown, and the last days may be short. Hatchling holds back the model calls a limit needs it for: its log says why.');
    return notes.length > 0 ? notes.join(' ') : null;
}
const LIMIT_NAMES = ['daily', 'monthly', 'dailySpend', 'monthlySpend'] as const;
type LimitName = typeof LIMIT_NAMES[number];
/** What a limit that's written and not saved is kept by. */
const limitKey = (name: LimitName): string => `limit ${name}`;
/** Lets go of limits that were written and not saved. */
function forgetLimits(unapplied: Unapplied): void {
    LIMIT_NAMES.forEach(name => { unapplied.delete(limitKey(name)); });
}
/** The limits form: all four at once, each empty for none. Limits that couldn't be read start empty, and say so. */
function limitsForm(ctx: AppContext, port: UsagePort, read: UsageLimits, unread: boolean, refresh: () => void, unapplied: Unapplied): HTMLElement {
    // Never what the broker said it couldn't read, whatever it sent.
    const limits = unread ? NO_LIMITS : read;
    const said: Readonly<Record<LimitName, string>> = { daily: tokensText(limits.daily), monthly: tokensText(limits.monthly), dailySpend: dollarsText(limits.dailySpend), monthlySpend: dollarsText(limits.monthlySpend) };
    const limitField = (label: string, name: LimitName): HTMLElement => field(label, name, unapplied.get(limitKey(name)) ?? said[name], { placeholder: 'No limit' });
    const form = h('form', { class: 'stack usage-limits', 'aria-label': 'Usage limits' }, ...(unread ? [h('p', { class: 'usage-note', role: 'status' }, 'Your limits couldn’t be read, so none is filled in here. Saving sets all four as you write them.')] : []), h('p', {}, 'Set the most tokens Hatchling may use, and the most its paid model calls may cost: OpenAI’s, Anthropic’s and OpenRouter’s. Past a token limit it refuses every model call, for chats and scheduled work alike, until the limit turns; past a spend limit, every paid one. A call already under way finishes. Write 500K or 2M tokens, and dollars like 100 or 12.50; a spend limit of 0 allows no paid call. Leave one empty for no limit.'), limitField('Most tokens a day', 'daily'), limitField('Most tokens a month', 'monthly'), limitField('Most spent a day, in dollars', 'dailySpend'), limitField('Most spent a month, in dollars', 'monthlySpend'), h('div', { class: 'feed-prompt-actions' }, h('button', { class: 'button primary', type: 'submit' }, 'Save limits')));
    // What the owner wrote is there when the page is drawn again; the rest is as it was last read.
    form.addEventListener('input', () => {
        for (const name of LIMIT_NAMES) {
            const value = valueOf(form, name);
            if (value === said[name])
                unapplied.delete(limitKey(name));
            else
                unapplied.set(limitKey(name), value);
        }
    });
    form.addEventListener('submit', (event) => {
        event.preventDefault();
        const daily = parseTokens(valueOf(form, 'daily'));
        const monthly = parseTokens(valueOf(form, 'monthly'));
        if (daily === undefined || monthly === undefined) {
            ctx.toast('Write a number of tokens, like 500K or 2M, or leave it empty for no limit.', true);
            return;
        }
        const dailySpend = parseDollars(valueOf(form, 'dailySpend'));
        const monthlySpend = parseDollars(valueOf(form, 'monthlySpend'));
        if (dailySpend === undefined || monthlySpend === undefined) {
            ctx.toast('Write a spend limit in dollars, like 100 or 12.50, or leave it empty for no limit.', true);
            return;
        }
        const sent = LIMIT_NAMES.map(name => ({ key: limitKey(name), value: unapplied.get(limitKey(name)) }));
        void port.setLimits({ daily, monthly, dailySpend, monthlySpend }).then((result) => {
            // What's written while it was on its way isn't saved, so it stays.
            if (result.ok)
                sent.filter(each => unapplied.get(each.key) === each.value).forEach(each => { unapplied.delete(each.key); });
            ctx.toast(result.message, !result.ok);
            refresh();
        });
    });
    return form;
}
/** The seven days as bars, oldest first, each scaled to the busiest. */
function bars(days: readonly UsageDay[]): HTMLElement {
    const busiest = Math.max(1, ...days.map(tokensOf));
    const chart = h('div', { class: 'usage-days', role: 'img', 'aria-label': `Tokens each day, the last ${days.length} days` });
    [...days].reverse().forEach((day, at, all) => {
        const tokens = tokensOf(day);
        const cost = day.costMicroUsd > 0 ? `, ${dollars(day.costMicroUsd)}` : '';
        const label = `${weekday(day.date)} ${day.date}: ${plural(tokens, 'token', 'tokens')}, ${plural(day.calls, 'model call', 'model calls')}${cost}`;
        const height = tokens === 0 ? 0 : Math.max(4, Math.round((tokens / busiest) * 100));
        chart.append(h('div', { class: `usage-day${at === all.length - 1 ? ' today' : ''}`, title: label }, h('span', { class: 'usage-track' }, h('span', { class: 'usage-bar', style: `height: ${height}%` })), h('span', { class: 'usage-day-label' }, at === all.length - 1 ? 'Today' : weekday(day.date))));
    });
    return chart;
}
/** Today, this month, and each spend limit, against what's been used; `brief` as General shows them. */
function meters(usage: Usage, brief: boolean): HTMLElement[] {
    // Never limits the broker said it couldn't read, whatever it sent.
    const limits = usage.limitsUnread ? NO_LIMITS : usage.limits;
    return [
        spanMeter('Today', usage.spent.today, limits.daily, 'midnight', brief ? null : summary(usage.days.slice(0, 1)), usage.spentUnread, brief),
        spanMeter(monthName(usage.spent.monthOf), usage.spent.month, limits.monthly, 'the 1st', null, usage.spentUnread, brief),
        ...(limits.dailySpend === null ? [] : [spendMeter('Spent today', usage.spent.costToday, limits.dailySpend, 'midnight', usage.spentUnread, brief)]),
        ...(limits.monthlySpend === null ? [] : [spendMeter(`Spent in ${monthName(usage.spent.monthOf)}`, usage.spent.costMonth, limits.monthlySpend, 'the 1st', usage.spentUnread, brief)]),
    ];
}
function counted(usage: Usage): HTMLElement[] {
    const week = usage.days;
    const weekTokens = week.reduce((sum, day) => sum + tokensOf(day), 0);
    const parts = [
        ...meters(usage, false),
        bars(week),
        h('div', { class: 'usage-meter' }, h('div', { class: 'split-row' }, h('span', {}, `Last ${week.length} days`), h('span', { class: 'quota-used' }, plural(weekTokens, 'token', 'tokens'))), h('p', {}, summary(week))),
    ];
    if (usage.models.length) {
        const share = (tokens: number): string => (weekTokens ? `${Math.round((tokens / weekTokens) * 100)}%` : plural(0, 'token', 'tokens'));
        parts.push(h('ul', { class: 'usage-models' }, ...usage.models.map(model => h('li', { class: 'split-row' }, h('span', {}, model.model), h('span', { class: 'muted' }, modelLine(model, share(tokensOf(model))))))));
        const unlisted = unlistedNote(usage.models);
        if (unlisted !== null)
            parts.push(h('p', { class: 'usage-note' }, unlisted));
    }
    return parts;
}
/** A model's line: its share of the tokens, its calls, how much of what it read came from its server's cache when any did, and what they cost when they cost anything. */
export function modelLine(model: UsageModel, share: string): string {
    const cost = model.costMicroUsd > 0 ? ` · ${dollars(model.costMicroUsd)}` : '';
    const cached = cachedShare(model);
    return `${share} · ${plural(model.calls, 'call', 'calls')}${cached === null ? '' : ` · ${cached} from cache`}${cost}`;
}
/** What the owner is told of models priced at their provider's dearest, for want of their own price. */
export function unlistedNote(models: readonly UsageModel[]): string | null {
    const names = models.filter(model => model.unlisted).map(model => model.model);
    if (names.length === 0)
        return null;
    const one = names.length === 1;
    return `Hatchling had no price for ${one ? 'a call' : 'calls'} to ${names.join(', ')}: the model isn’t on its price list, or OpenRouter didn’t say what it charged. ${one ? 'It was' : 'They were'} counted at the dearest listed price, so what you’re billed may be less.`;
}
/** Where the costs come from, when any call cost anything: the price list's date, or OpenRouter's own word. */
export function costNote(usage: Usage): string | null {
    if (!usage.days.some(day => day.costMicroUsd > 0) || usage.pricesOf === '')
        return null;
    const at = new Date(`${usage.pricesOf}T12:00:00`);
    const date = Number.isNaN(at.getTime()) ? usage.pricesOf : at.toLocaleDateString('en', { day: 'numeric', month: 'long', year: 'numeric' });
    return `Costs are worked out when each call is counted: at OpenAI’s and Anthropic’s list prices as this version of Hatchling has them (of ${date}), and at what OpenRouter says it charged.`;
}
/** What Usage says when there's nothing counted to show: it's being read, couldn't be, or this install counts none. */
function uncounted(state: UsageState | undefined): string | null {
    if (state === undefined || state.kind === 'unread')
        return 'Reading what your model used…';
    if (state.kind === 'failed')
        return `Hatchling couldn’t say what your model used: ${state.detail}`;
    return state.usage.counted ? null : 'Hatchling counts model usage when scheduling is on (HATCHLING_SCHEDULER_DIR): every chat runs on it.';
}
/** That limits, or a count toward them, couldn't be read, over what's shown of the rest. */
function unreadSaid(usage: Usage): HTMLElement[] {
    const unread = unreadNote(usage);
    return unread === null ? [] : [h('p', { class: 'usage-note', role: 'status' }, unread)];
}
/** Usage as General shows it: where today and this month stand, and the way to the days, the models and the limits. `quiet` when the page already says why it isn't read. */
export function usageCard(ctx: AppContext, nav: SettingsNavigation, quiet = false): HTMLElement {
    const state = ctx.usage?.current();
    const nothing = quiet ? NOT_READ : uncounted(state);
    // Limits written there before and never saved would look like the ones that are set.
    const open = (): void => {
        forgetLimits(nav.unapplied);
        nav.open('usage');
    };
    const shown = nothing !== null || state?.kind !== 'read' ? [h('p', { class: quiet ? 'muted' : undefined }, nothing)] : [...unreadSaid(state.usage), ...meters(state.usage, true), button('Last 7 days, models and limits', open, { variant: 'link', className: 'upgrade-link', id: 'open-usage' })];
    return h('section', { class: 'general-section' }, h('h3', { id: 'general-usage', tabindex: -1 }, 'Usage'), h('div', { class: 'settings-group usage-group usage-card' }, ...shown));
}
/** The Usage section whole, from what `ctx`'s usage port last read; `refresh` draws Settings again. */
export function liveUsage(ctx: AppContext, refresh: () => void, unapplied: Unapplied = new Map()): HTMLElement {
    const port = ctx.usage;
    const state = port?.current();
    const group = h('div', { class: 'settings-group usage-group' });
    const nothing = uncounted(state);
    if (nothing !== null)
        group.append(h('p', {}, nothing));
    else if (state?.kind === 'read') {
        group.append(...unreadSaid(state.usage), ...counted(state.usage), h('p', { class: 'usage-note' }, ['Counted by Hatchling from what your model server reports with each reply: chats, scheduled work and subagents. A call whose server reports no usage counts nothing toward a limit.', costNote(state.usage)].filter(Boolean).join(' ')));
    }
    const section = h('section', { class: 'general-section' }, h('h3', {}, 'Usage'), group);
    if (port && state?.kind === 'read' && state.usage.counted)
        section.append(h('h3', {}, 'Limits'), h('div', { class: 'settings-group usage-group' }, limitsForm(ctx, port, state.usage.limits, state.usage.limitsUnread, refresh, unapplied)));
    return section;
}
