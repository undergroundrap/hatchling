// What General says of the settings it couldn't read. Not connected, or when
// several couldn't be read for one reason, that's said once over the page,
// with what helps, and each of them only says that it isn't read. One that
// failed alone, or for a reason of its own, says so itself.
import type { AppContext } from '../../app/context.js';
import { listFailed } from '../../components/content-state.js';
import type { ReadRefusal } from '../../session/refusal.js';
import { waitingChats } from '../chat/side-chats.js';
import { connectionNote } from '../connection/standing.js';
import { modelAsked, modelUnsent } from './model-asking.js';
type Part = 'model' | 'memory' | 'pause' | 'usage';
/** The parts as General has them, in its order. */
const PARTS: readonly Part[] = ['model', 'memory', 'pause', 'usage'];
const NAMES: Readonly<Record<Part, string>> = { model: 'model', memory: 'memory setting', pause: 'pause', usage: 'usage' };
/** Said in a part's own place while the page says why over it. */
export const NOT_READ = 'It shows here once it’s read.';
/** What Hatchling's refusal comes to, said of several parts at once. */
const REFUSED: Readonly<Record<ReadRefusal, string>> = { 'may-not': 'This connection may not read them.', 'could-not': 'Hatchling couldn’t say what they are.' };
const NO_CLAIM = 'What they’re set to isn’t shown until they can be read.';
const HELPS = '`hatchling-broker doctor`, run as root, checks everything.';
/** Whether what `part` shows was read, on this connection or before it was lost. */
function isRead(ctx: AppContext, part: Part): boolean {
    switch (part) {
        case 'model': return ctx.model?.current().kind === 'read';
        case 'memory': return (ctx.memoryDetails?.mode() ?? 'unread') !== 'unread';
        case 'pause': return ctx.setup?.current().kind === 'read';
        case 'usage': return ctx.usage?.current().kind === 'read';
    }
}
/** Why `part` couldn't be read, in words two parts can share. None while it's read, or being read, or when why isn't known. */
function reason(ctx: AppContext, part: Part): string | null {
    if (part === 'memory') {
        const refused = isRead(ctx, part) || ctx.memoryDetails?.listed() !== 'failed' ? null : ctx.memoryDetails.refused?.() ?? null;
        return refused === null ? null : REFUSED[refused];
    }
    const state = part === 'model' ? ctx.model?.current() : part === 'pause' ? ctx.setup?.current() : ctx.usage?.current();
    return state?.kind !== 'failed' ? null : state.refused === undefined ? state.detail : REFUSED[state.refused];
}
function readAgain(ctx: AppContext, part: Part): Promise<void> {
    const asked = part === 'model' ? ctx.model?.refresh() : part === 'memory' ? ctx.memoryDetails?.retry() : part === 'pause' ? ctx.setup?.refresh() : ctx.usage?.refresh();
    return asked ?? Promise.resolve();
}
function listed(parts: readonly Part[]): string {
    const names = parts.map(part => NAMES[part]);
    return `${names.slice(0, -1).join(', ')} and ${names.at(-1) ?? ''}`;
}
/** What several parts of General share when they aren't read: the notes over the page, and which parts those speak for. */
export function generalStanding(ctx: AppContext): {
    readonly notes: readonly HTMLElement[];
    readonly quiet: ReadonlySet<Part>;
} {
    const lost = connectionNote(ctx, PARTS.some(part => isRead(ctx, part)), 'reconnect-settings');
    if (lost !== null)
        return { notes: [lost], quiet: new Set(PARTS.filter(part => !isRead(ctx, part))) };
    const notes: HTMLElement[] = [];
    const quiet = new Set<Part>();
    const reasons = PARTS.map(part => reason(ctx, part));
    for (const why of new Set(reasons)) {
        const parts = PARTS.filter((_, place) => reasons[place] === why);
        if (why === null || parts.length < 2)
            continue;
        parts.forEach(part => quiet.add(part));
        const again = (): Promise<boolean> => Promise.all(parts.map(part => readAgain(ctx, part))).then(() => parts.every(part => isRead(ctx, part)));
        // By its place, not by what it names: as they're read one by one it stays the button that was pressed.
        notes.push(listFailed(`general-${notes.length}`, `${why} ${NO_CLAIM} ${HELPS}`, again, `retry-general-${notes.length}`, `Your ${listed(parts)} couldn’t be read`));
    }
    return { notes, quiet };
}
/** Everything General, its places and Your security show of this install, and how it was read, as it stands now: they're drawn again when this changes. */
export function generalReads(ctx: AppContext): readonly unknown[] {
    const setup = ctx.setup?.current();
    // How full the agent's computer is changes by the minute, and isn't shown here.
    const shown = setup?.kind === 'read' ? { ...setup.setup, roomDisk: null, stopped: null, lastBackup: null } : setup;
    return [ctx.delivery.connection, ctx.model?.current(), shown, ctx.usage?.current(), ctx.memoryDetails?.mode(), ctx.memoryDetails?.listed(), ctx.memoryDetails?.refused?.(), modelAsked(ctx.model), modelUnsent(ctx.model), waitingChats(ctx)];
}
