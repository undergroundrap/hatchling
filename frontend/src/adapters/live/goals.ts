// The owner's goals, as the broker keeps them: the same goals the agent reads
// in a chat and a feed. Loaded when the connection opens and after each change,
// set and changed from the Goals page, and closed as reached or set aside. The
// list is the broker's, never this app's guess: until it answers it is empty.
import type { CommandResult, Goal, GoalCategory } from '../../protocol/models.js';
import type { GoalListView, GoalsPort } from '../../session/goals.js';
import type { LiveClient } from './client.js';
import type { GoalOp, GoalResult, GoalView } from './protocol/generated.js';
type WireCategory = NonNullable<GoalView['category']>;
/** Each part of life, as Hatchling keeps it and as the page names it. */
const CATEGORIES: Readonly<Record<WireCategory, GoalCategory>> = {
    health: 'Health & fitness',
    relationships: 'Relationships',
    money: 'Money',
    career: 'Career',
    interests: 'Interests',
    productivity: 'Productivity',
    other: 'Something else',
};
const WIRE: Readonly<Record<GoalCategory, WireCategory>> = {
    'Health & fitness': 'health',
    'Relationships': 'relationships',
    'Money': 'money',
    'Career': 'career',
    'Interests': 'interests',
    'Productivity': 'productivity',
    'Something else': 'other',
};
/** What each answer to a change says. */
const SAID: Readonly<Record<Exclude<GoalResult['result'], 'listed' | 'saved'>, string>> = {
    not_found: 'That goal is no longer there.',
    already_closed: 'That goal is closed, so it can’t change. Set a new one instead.',
    rejected: 'Hatchling didn’t accept that: a goal’s title is one line, and the title and detail each have a length they may not pass.',
    limit_reached: 'You have as many goals as Hatchling keeps. Close one to set another.',
    off: 'Hatchling keeps no goals on this install: its configuration doesn’t give them a place (HATCHLING_GOALS_DIR).',
    failed: 'Hatchling couldn’t change your goals. Its log says why.',
};
const REFUSED = 'This connection may not change your goals.';
const UNEXPECTED = 'Hatchling answered with something else, so the change is not confirmed. Check your goals again.';
/** A broker timestamp in Unix seconds, as a date on the person's clock. */
function day(seconds: number): string {
    return new Date(seconds * 1000).toLocaleDateString(undefined, { month: 'short', day: 'numeric', year: 'numeric' });
}
/** `goal` as the Goals page shows it. */
export function goalOf(goal: GoalView): Goal {
    const ended = goal.state === 'achieved' ? 'Reached' : goal.state === 'abandoned' ? 'Set aside' : null;
    const timeline = [{ date: day(goal.created_at), text: 'Set' }];
    if (ended !== null)
        timeline.push({ date: day(goal.updated_at), text: ended });
    else if (goal.updated_at !== goal.created_at)
        timeline.push({ date: day(goal.updated_at), text: 'Changed' });
    return {
        id: goal.id,
        kind: 'user',
        title: goal.title,
        description: goal.detail,
        // One set in a chat, or before this was asked, is for none in particular.
        category: goal.category ? CATEGORIES[goal.category] : 'Something else',
        status: goal.state === 'open' ? 'open' : 'closed',
        pulse: ended === null ? goal.detail || `Set ${day(goal.created_at)}` : `${ended} ${day(goal.updated_at)}`,
        pulseKind: ended === null ? 'monitoring' : 'milestone',
        attention: false,
        due: null,
        timeline,
    };
}
export class LiveGoals implements GoalsPort {
    readonly #client: LiveClient;
    readonly #changed: () => void;
    readonly #nextId: () => string;
    #goals: readonly Goal[] = [];
    #listed: GoalListView = 'unread';
    #ready = false;
    #fresh = false;
    /** The newest read under way. */
    #reading: Promise<void> | null = null;
    constructor(client: LiveClient, changed: () => void, nextId: () => string) {
        this.#client = client;
        this.#changed = changed;
        this.#nextId = nextId;
        client.subscribe(() => this.#watch());
    }
    /** Every goal: open first, the most recently changed first within each. */
    goals(): readonly Goal[] {
        return this.#goals;
    }
    listed(): GoalListView {
        return this.#listed;
    }
    fresh(): boolean {
        return this.#fresh;
    }
    opened(): Promise<void> {
        if (this.#ready)
            return this.#reading ?? this.refresh();
        // Not connected, there's nothing to ask: a list that was never read couldn't be.
        if (this.#listed === 'unread') {
            this.#listed = 'failed';
            this.#changed();
        }
        return Promise.resolve();
    }
    refresh(): Promise<void> {
        const reading: Promise<void> = this.#read().finally(() => {
            if (this.#reading === reading)
                this.#reading = null;
        });
        this.#reading = reading;
        return reading;
    }
    async #read(): Promise<void> {
        const outcome = await this.#ask({ op: 'list' });
        if (outcome?.result !== 'listed') {
            const listed = outcome?.result === 'off' ? 'off' : 'failed';
            if (listed === this.#listed)
                return;
            this.#listed = listed;
            if (listed === 'off')
                this.#goals = [];
            this.#changed();
            return;
        }
        this.#listed = 'read';
        this.#fresh = true;
        this.#goals = outcome.goals.map(goalOf);
        this.#changed();
    }
    create(title: string, detail: string, category: GoalCategory): Promise<CommandResult> {
        return this.#change({ op: 'create', title: title.trim(), detail: detail.trim(), category: WIRE[category] }, 'Goal set.');
    }
    /** Without a `category`, the goal keeps the one it has. */
    update(id: string, title: string, detail: string, category?: GoalCategory): Promise<CommandResult> {
        return this.#change({ op: 'update', id, title: title.trim(), detail: detail.trim(), ...(category === undefined ? {} : { category: WIRE[category] }) }, 'Saved.');
    }
    close(id: string, achieved: boolean): Promise<CommandResult> {
        return this.#change({ op: 'close', id, achieved }, achieved ? 'Marked reached. It stays in Closed goals.' : 'Set aside. It stays in Closed goals.');
    }
    async #change(op: GoalOp, done: string): Promise<CommandResult> {
        const reply = await this.#client.request(this.#nextId(), { action: 'manage_goals', op });
        if (reply.kind !== 'answered')
            return { ok: false, message: reply.detail };
        const result = reply.result;
        if (result.result === 'refused')
            return { ok: false, message: REFUSED };
        if (result.result !== 'goals' || result.outcome.result === 'listed')
            return { ok: false, message: UNEXPECTED };
        const outcome = result.outcome;
        if (outcome.result === 'saved') {
            await this.refresh();
            return { ok: true, message: done };
        }
        if (outcome.result === 'not_found' || outcome.result === 'already_closed')
            await this.refresh();
        return { ok: false, message: SAID[outcome.result] };
    }
    /** Load the list each time the connection opens. */
    #watch(): void {
        const ready = this.#client.connection().kind === 'ready';
        if (ready && !this.#ready) {
            // What the last connection couldn't, this one may.
            if (this.#listed === 'failed')
                this.#listed = 'unread';
            void this.refresh();
        }
        if (!ready)
            this.#fresh = false;
        this.#ready = ready;
    }
    async #ask(op: GoalOp): Promise<GoalResult | undefined> {
        const reply = await this.#client.request(this.#nextId(), { action: 'manage_goals', op });
        return reply.kind === 'answered' && reply.result.result === 'goals' ? reply.result.outcome : undefined;
    }
}
