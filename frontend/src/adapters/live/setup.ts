// What's set up on this machine, read when the connection opens and whenever the
// owner comes back from their terminal. Only the broker says; this app never
// guesses, and what it reads is counts and a date, never a key.
import { refusalOf } from '../../session/refusal.js';
import type { LiveClient, Refusal } from './client.js';
import type { MissedFire, RoomDiskView as WireRoomDisk, SetupState as WireSetup } from './protocol/generated.js';
import type { AwayAfterView, AwayOutcome, MissedFireView, PauseOutcome, RoomDiskView, SetupChoice, SetupPort, SetupState, SetupView } from '../../session/setup.js';
const REFUSED = 'Hatchling couldn’t say what’s set up. `hatchling-broker doctor`, run as root, checks everything.';
const UNEXPECTED = 'Hatchling answered with something else.';
/** Why a pause or resume was refused, in words. */
const PAUSE_REFUSED: Readonly<Record<'pause' | 'resume', Readonly<Record<Refusal | 'too_big', string>>>> = {
    pause: {
        not_connected: 'Not connected to Hatchling, so it wasn’t asked.',
        bad_request: 'Hatchling didn’t understand the request: this app and Hatchling may be different versions.',
        not_granted: 'Only you can pause Hatchling, from your own app or its command line.',
        unavailable: 'Hatchling couldn’t pause: scheduling may be off, or its pause couldn’t be written. Any scheduled work that was running is stopped. Its log says why: `journalctl -u hatchling`.',
        too_big: 'Hatchling’s answer was too long to send.',
    },
    resume: {
        not_connected: 'Not connected to Hatchling, so it wasn’t asked.',
        bad_request: 'Hatchling didn’t understand the request: this app and Hatchling may be different versions.',
        not_granted: 'Only you can resume Hatchling, from your own app or its command line.',
        unavailable: 'Hatchling couldn’t resume, and it’s still paused, though some schedules may have moved on. Its log says why: `journalctl -u hatchling`.',
        too_big: 'Hatchling’s answer was too long to send.',
    },
};
/** Why the away setting was refused, in words. */
const AWAY_REFUSED: Readonly<Record<Refusal | 'too_big', string>> = {
    not_connected: 'Not connected to Hatchling, so it wasn’t asked.',
    bad_request: 'Hatchling didn’t take that setting: this app and Hatchling may be different versions.',
    not_granted: 'Only you can set when Hatchling pauses itself, from your own app.',
    unavailable: 'Hatchling couldn’t keep the setting: scheduling may be off, or it couldn’t be written. Its log says why: `journalctl -u hatchling`.',
    too_big: 'Hatchling’s answer was too long to send.',
};
/** The broker's away setting, in the app's words: days, or never. */
function awayOf(after: WireSetup['away']): AwayAfterView | null {
    if (after === undefined || after === null)
        return null;
    return after === 'never' ? 'never' : after.days;
}
/** A schedule's missed fires, in the app's words. */
function missedOf(fire: MissedFire): MissedFireView {
    return { scheduleId: fire.schedule_id, first: fire.first, count: fire.count, once: fire.once ?? false };
}
function storageKey(choice: SetupChoice): string {
    return `hatchling.setup.${choice}`;
}
/** The broker's word for the agent's computer, in the app's: numbers and a fixed reason. */
export function roomDiskOf(disk: WireRoomDisk): RoomDiskView {
    return {
        state: disk.state,
        off: disk.off ?? null,
        cap: disk.cap ?? null,
        used: disk.used ?? null,
        free: disk.free ?? null,
        onDisk: disk.on_disk ?? null,
        hostFree: disk.host_free ?? null,
    };
}
/** The broker's word, in the app's. */
export function setupOf(setup: WireSetup): SetupView {
    return {
        tier: setup.vault.tier,
        keys: setup.vault.keys,
        codes: setup.vault.codes,
        codesUnconfirmed: setup.vault.codes_unconfirmed ?? false,
        lastBackup: setup.last_backup ?? null,
        windowsSetup: setup.windows_setup ?? false,
        roomDisk: setup.room_disk ? roomDiskOf(setup.room_disk) : null,
        processLimitsOnly: setup.process_limits_only ?? false,
        keepRunning: setup.keep_running ?? null,
        stopped: setup.stopped ? { from: setup.stopped.from, to: setup.stopped.to } : null,
        paused: setup.paused ? { since: setup.paused.since ?? null, by: setup.paused.by } : null,
        away: awayOf(setup.away),
    };
}
export class LiveSetup implements SetupPort {
    readonly #client: LiveClient;
    readonly #changed: () => void;
    readonly #nextId: () => string;
    #state: SetupState = { kind: 'unread' };
    readonly #chosen = new Set<SetupChoice>();
    #ready = false;
    readonly #answered: () => void;
    /** `answered` is told when a pause or resume may have been done, so what it changes is read again. */
    constructor(client: LiveClient, changed: () => void, nextId: () => string, answered: () => void) {
        this.#client = client;
        this.#changed = changed;
        this.#nextId = nextId;
        this.#answered = answered;
        client.subscribe(() => this.#watch());
    }
    current(): SetupState {
        return this.#state;
    }
    async refresh(): Promise<void> {
        const reply = await this.#client.request(this.#nextId(), { action: 'read_setup' });
        if (reply.kind !== 'answered') {
            // Nothing learned: what was read still stands, and the connection's banner says why.
            if (this.#state.kind !== 'read')
                this.#state = { kind: 'failed', detail: reply.detail };
        }
        else if (reply.result.result === 'setup')
            this.#state = { kind: 'read', setup: setupOf(reply.result.setup) };
        else
            this.#state = reply.result.result === 'refused' ? { kind: 'failed', detail: REFUSED, refused: refusalOf(reply.result.reason) } : { kind: 'failed', detail: UNEXPECTED };
        this.#changed();
    }
    pause(): Promise<PauseOutcome> {
        return this.#pausing('pause');
    }
    resume(): Promise<PauseOutcome> {
        return this.#pausing('resume');
    }
    /** Asks the broker to set the away setting, then reads what's set up again, whatever came of it. */
    async setAway(after: AwayAfterView): Promise<AwayOutcome> {
        const reply = await this.#client.request(this.#nextId(), { action: 'set_away', after: after === 'never' ? 'never' : { days: after } });
        let outcome: AwayOutcome;
        if (reply.kind === 'unsent')
            outcome = { kind: 'failed', detail: reply.detail };
        else if (reply.kind === 'unknown')
            outcome = { kind: 'uncertain', detail: reply.detail };
        else if (reply.result.result === 'away')
            outcome = { kind: 'set' };
        else if (reply.result.result === 'refused')
            outcome = { kind: 'failed', detail: AWAY_REFUSED[reply.result.reason] };
        else
            // An answer not to this ask: what's set is read again, not assumed.
            outcome = { kind: 'uncertain', detail: UNEXPECTED };
        await this.refresh();
        return outcome;
    }
    /** Asks the broker to `pause` or `resume`, then reads what's set up again, whatever came of it. */
    async #pausing(asked: 'pause' | 'resume'): Promise<PauseOutcome> {
        const reply = await this.#client.request(this.#nextId(), { action: asked });
        let outcome: PauseOutcome;
        if (reply.kind === 'unsent')
            outcome = { kind: 'failed', detail: reply.detail };
        else if (reply.kind === 'unknown')
            outcome = { kind: 'uncertain', detail: reply.detail };
        else if (reply.result.result === 'paused' && asked === 'pause')
            outcome = { kind: 'paused' };
        else if (reply.result.result === 'resumed' && asked === 'resume')
            outcome = { kind: 'resumed', missed: reply.result.missed.map(missedOf) };
        else if (reply.result.result === 'refused')
            outcome = { kind: 'failed', detail: PAUSE_REFUSED[asked][reply.result.reason] };
        else
            outcome = { kind: 'failed', detail: UNEXPECTED };
        // Resuming moves schedules on and removes a one-shot that missed its
        // fire, with no event of its own: what's listed is read again.
        if (outcome.kind !== 'failed')
            this.#answered();
        await this.refresh();
        return outcome;
    }
    /** Whether `choice` was made, here or in an earlier visit in this browser. */
    remembers(choice: SetupChoice): boolean {
        if (this.#chosen.has(choice))
            return true;
        try {
            return window.localStorage.getItem(storageKey(choice)) === 'yes';
        }
        catch {
            return false;
        }
    }
    /** Holds `choice` for this page, and for later visits if this browser keeps anything. */
    remember(choice: SetupChoice): void {
        this.#chosen.add(choice);
        try {
            window.localStorage.setItem(storageKey(choice), 'yes');
        }
        catch {
            this.#changed();
        }
    }
    /** Read it each time the connection opens. */
    #watch(): void {
        const ready = this.#client.connection().kind === 'ready';
        if (ready && !this.#ready)
            void this.refresh();
        this.#ready = ready;
    }
}
