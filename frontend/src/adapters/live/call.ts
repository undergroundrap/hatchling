// The app's end of a call (WO-049). The microphone is asked for first, then the
// broker; its sound goes up in order, silence while it's muted and let go of,
// and what comes back is played. A call belongs to this connection: when that goes, so does
// the call, and nothing starts another but the owner.
import type { CallPhase, CallPort, CallSound, CallView } from '../../session/call.js';
import type { CallFrame, LiveClient, Refusal, Reply } from './client.js';
import type { CallOver, CallRefusal } from './protocol/generated.js';
import { MAIN_CHAT, wireChat } from './chat-id.js';
import { keepReady, lastReady } from './call-time.js';
import { base64 } from './inbox.js';
const NO_VOICE = 'Hatchling’s voice isn’t on this computer yet. In a terminal, run: sudo hatchling-broker voice on. On Windows, open Turn on voice from the Start menu.';
const NO_CALLS = 'This installation of Hatchling can’t make calls: the part that hears and speaks isn’t set up. In a terminal, this says more: sudo hatchling-broker doctor. On Windows: wsl -d hatchling-wsl -u root -- hatchling-broker doctor.';
const CUT_OFF = 'The call ended: the app lost its connection to Hatchling.';
const REFUSED: Readonly<Record<Refusal, string>> = {
    not_granted: 'This connection may not call Hatchling.',
    bad_request: 'A call is made in the main chat only.',
    unavailable: NO_CALLS,
    not_connected: 'Not connected to Hatchling, so no call was made.',
};
const NOT_STARTED: Readonly<Record<CallRefusal, string>> = {
    no_voice: NO_VOICE,
    unknown_voice: 'Hatchling doesn’t have that voice.',
    no_room: 'There isn’t enough memory free for a call: it needs 3 GB. Close something large and try again.',
    busy: 'A call is already on, in another window.',
    failed: 'The call couldn’t be started. Hatchling’s log says why.',
    paused: 'Hatchling is paused. Resume it to call.',
    unknown_call: 'The call is over.',
    out_of_step: 'The call is over.',
};
/** How many pieces of sound, a tenth of a second each, may wait for their answers: more, and what's said comes too late. */
const WAITING = 50;
/** And how many while the broker is busy with something else of this page's, as with a file it's given: it takes them after that, and knows when each was said. */
const BEHIND = 600;
/** The least that may be a voice, as the mean of a piece's squares, and how many such pieces are one: the broker's listener goes by the same loudness, in shorter parts, and takes less for a click too. */
const VOICE = 40000;
const VOICED = 3;
/** After how many pieces with no voice in them the owner is told which microphone it is. */
const QUIET = 100;
const ENDED: Readonly<Record<CallOver, string>> = {
    ended: 'The call is over.',
    listener_stopped: 'The call ended: Hatchling’s listening stopped. Its log says why.',
    speaker_stopped: 'The call ended: Hatchling’s voice stopped. Its log says why.',
    too_far_behind: 'The call ended: this computer couldn’t keep up with what was said.',
    paused: 'The call ended because Hatchling was paused.',
    long_silence: 'The call ended: nobody had said anything for ten minutes.',
    too_long: 'The call ended: one lasts an hour at most. You can call again.',
};
/** For a call that ended, though nobody asked for it, before anything said in it could be made out. */
const UNHEARD = 'What you said in it may not have been sent: if it isn’t in the chat, say it again.';
const START = { action: 'start_call', chat_id: wireChat(MAIN_CHAT) } as const;
/** A call, from the owner asking for it. */
interface Calling {
    /** The broker's id for it, once it started. */
    id: string | undefined;
    /** The place of the next piece of sound. */
    seq: number;
    /** How many pieces aren't answered yet. */
    waiting: number;
    /** Whether they wait for something else the broker was busy with: until they're few again, they may be many. */
    behind: boolean;
    /** How often the owner asked for no more of an answer, and wasn't answered yet: what comes until then is of before. */
    hushing: number;
    /** Whether the microphone is being asked for again. */
    unmuting: boolean;
    /** How many pieces the open microphone gave with no voice in them, until the first with one: null from then on. */
    quiet: number | null;
    /** How many it gave that were loud enough for one. */
    voiced: number;
    /** What the browser calls the microphone it's had with. */
    name: string;
    /** When it began to get ready, by this page's clock, until it's ready. */
    since: number | null;
}
const NONE: CallView = { kind: 'none' };
const ASKING: CallView = { kind: 'on', phase: 'microphone', muted: false, unsent: null };
/** Samples as the wire carries them: 16-bit and little-endian, whatever this computer is. */
export function bytesOf(samples: Int16Array): Uint8Array {
    const view = new DataView(new ArrayBuffer(samples.length * 2));
    samples.forEach((sample, at) => view.setInt16(at * 2, sample, true));
    return new Uint8Array(view.buffer);
}
/** The samples in `data`, as the wire carries them. */
export function samplesOf(data: string): Int16Array {
    const bytes = Uint8Array.from(atob(data), letter => letter.charCodeAt(0));
    const view = new DataView(bytes.buffer);
    return Int16Array.from({ length: Math.floor(bytes.length / 2) }, (_, at) => view.getInt16(at * 2, true));
}
/** Whether `samples` are loud enough to be a voice. */
const isVoice = (samples: Int16Array): boolean => samples.reduce((sum, sample) => sum + sample * sample, 0) >= VOICE * samples.length;
export class LiveCall implements CallPort {
    readonly #client: LiveClient;
    readonly #publish: () => void;
    readonly #nextId: () => string;
    readonly #sound: CallSound | undefined;
    #view: CallView = NONE;
    #calling: Calling | undefined;
    /** The last call asked of the broker, and what it answered: the next is asked for after it, or the broker finds that one on. */
    #asked: Promise<unknown> = Promise.resolve();
    /** Without `sound`, as on a page with no microphone to offer, no call is offered. */
    constructor(client: LiveClient, publish: () => void, nextId: () => string, sound?: CallSound) {
        this.#client = client;
        this.#publish = publish;
        this.#nextId = nextId;
        this.#sound = sound;
        client.onCall(frame => this.#apply(frame));
    }
    takes(chatId: string): boolean {
        return this.#sound !== undefined && chatId === MAIN_CHAT;
    }
    current(): CallView {
        return this.#view;
    }
    level(): number {
        const [view, sound] = [this.#view, this.#sound];
        if (view.kind !== 'on' || sound === undefined)
            return 0;
        if (view.phase === 'speaking')
            return sound.level('played');
        return view.phase !== 'microphone' && view.phase !== 'working' && !view.muted ? sound.level('heard') : 0;
    }
    start(): void {
        if (this.#sound === undefined || this.#calling !== undefined)
            return;
        // Before the owner is asked for the microphone.
        const why = this.#client.held(START);
        if (why !== '') {
            this.#show({ kind: 'over', detail: why, asked: false, held: true });
            return;
        }
        const calling: Calling = { id: undefined, seq: 0, waiting: 0, behind: false, hushing: 0, unmuting: false, quiet: 0, voiced: 0, name: '', since: null };
        this.#calling = calling;
        this.#show(ASKING);
        void this.#begin(calling, this.#sound);
    }
    async #begin(calling: Calling, sound: CallSound): Promise<void> {
        const opened = await sound.open((samples, isBlank) => this.#heard(calling, samples, isBlank), () => this.#over(calling, 'The call ended: the microphone stopped.'));
        if (calling !== this.#calling) {
            // Ended while the owner was being asked: what opened since is let go.
            if (this.#calling === undefined)
                sound.close();
            return;
        }
        if (opened !== 'open') {
            this.#over(calling, opened === 'refused' ? 'The browser didn’t let Hatchling use the microphone, so no call was made. Allow it in the address bar and try again.' : 'No microphone was found, so no call was made.');
            return;
        }
        calling.name = sound.microphone();
        calling.since = performance.now();
        this.#change({ phase: 'starting', ready: { since: calling.since, usual: lastReady() } });
        await this.#asked;
        if (calling !== this.#calling)
            return;
        const asked = this.#client.request(this.#nextId(), START);
        this.#asked = asked;
        const reply = await asked;
        const started = reply.kind === 'answered' && reply.result.result === 'call_started' ? reply.result.call_id : undefined;
        if (calling !== this.#calling) {
            // Ended before the broker answered: the call it made is ended too.
            if (started !== undefined)
                void this.#client.request(this.#nextId(), { action: 'end_call', call_id: started });
            return;
        }
        if (started === undefined) {
            this.#over(calling, this.#why(reply), reply.kind === 'unsent' && reply.held === 'file');
            return;
        }
        calling.id = started;
        this.#change({ phase: 'getting_ready' });
    }
    /** Why `reply` isn't what was asked for. */
    #why(reply: Reply): string {
        if (reply.kind !== 'answered')
            return reply.kind === 'unknown' ? CUT_OFF : reply.held !== undefined ? reply.detail : REFUSED.not_connected;
        if (reply.result.result === 'call_refused')
            return NOT_STARTED[reply.result.reason];
        return reply.result.result === 'refused' ? REFUSED[reply.result.reason] : 'Hatchling answered with something else, so the call ended.';
    }
    #heard(calling: Calling, samples: Int16Array, isBlank: boolean): void {
        if (calling !== this.#calling)
            return;
        if (!isBlank)
            this.#listenFor(calling, samples);
        if (calling.id === undefined)
            return;
        const isAlone = this.#client.waiting() <= calling.waiting;
        calling.behind = !isAlone || (calling.behind && calling.waiting >= WAITING);
        if (calling.waiting >= (calling.behind ? BEHIND : WAITING)) {
            this.#over(calling, 'The call ended: the connection to Hatchling is too slow for one.');
            return;
        }
        calling.waiting++;
        // What was recorded before it was muted isn't sent after it either.
        const isMuted = this.#view.kind === 'on' && this.#view.muted;
        const data = base64(bytesOf(isMuted ? new Int16Array(samples.length) : samples));
        const action = { action: 'call_sound', call_id: calling.id, seq: calling.seq++, data } as const;
        void this.#client.request(this.#nextId(), action).then(reply => {
            calling.waiting--;
            if (reply.kind === 'answered' && reply.result.result === 'call_taken')
                return;
            // One piece out of step is let go of: those after it are taken.
            if (reply.kind === 'answered' && reply.result.result === 'call_refused' && reply.result.reason === 'out_of_step')
                return;
            this.#over(calling, reply.kind === 'answered' ? this.#why(reply) : CUT_OFF);
        });
    }
    /** Tells the owner which microphone it is, once nothing it gave can have been a voice for a while, and no more once something can. */
    #listenFor(calling: Calling, samples: Int16Array): void {
        const view = this.#view;
        // Muted, or as an answer is read out, silence comes whatever the microphone hears.
        if (calling.quiet === null || view.kind !== 'on' || view.muted || view.phase === 'speaking')
            return;
        if (isVoice(samples)) {
            if (++calling.voiced === VOICED)
                this.#hears(calling);
        }
        else if (++calling.quiet === QUIET)
            this.#change({ quiet: calling.name });
    }
    /** The microphone works: nothing is said against it any more. */
    #hears(calling: Calling): void {
        calling.quiet = null;
        this.#change({ quiet: null });
    }
    /** What the broker says of the call. One of a call that's over changes nothing. */
    #apply(frame: CallFrame): void {
        const calling = this.#calling;
        if (calling === undefined || calling.id !== frame.call_id)
            return;
        const { update } = frame;
        switch (update.told) {
            case 'state':
                if (update.now.state === 'over')
                    this.#letGo({ kind: 'over', detail: ENDED[update.now.why], asked: update.now.why === 'ended' });
                else
                    this.#goOn(calling, update.now.state);
                return;
            case 'heard':
                this.#hears(calling);
                // What was sent shows in the chat, as the message it is.
                this.#change({ unsent: update.became === 'sent' ? null : update.words });
                return;
            case 'speech':
                if (calling.hushing === 0)
                    this.#sound?.play(samplesOf(update.data));
                return;
            case 'hush':
                this.#sound?.hush();
                return;
        }
    }
    /** Shows `phase`, and keeps how long the call took to be ready, once it is. */
    #goOn(calling: Calling, phase: CallPhase): void {
        if (calling.since !== null && phase !== 'getting_ready') {
            keepReady(performance.now() - calling.since);
            calling.since = null;
        }
        this.#change({ phase });
    }
    mute(muted: boolean): void {
        const [calling, view, sound] = [this.#calling, this.#view, this.#sound];
        if (calling === undefined || sound === undefined || view.kind !== 'on' || view.phase === 'microphone' || view.muted === muted || calling.unmuting)
            return;
        if (muted) {
            sound.mute();
            this.#change({ muted });
            return;
        }
        calling.unmuting = true;
        const before = calling.name;
        void sound.unmute().then(opened => {
            calling.unmuting = false;
            if (opened !== 'open')
                this.#over(calling, opened === 'refused' ? 'The call ended: the browser didn’t let Hatchling use the microphone again.' : 'The call ended: the microphone wasn’t found again.');
            else if (calling === this.#calling) {
                calling.name = sound.microphone();
                // Another microphone has yet to show that it works.
                if (calling.name !== before)
                    [calling.quiet, calling.voiced] = [0, 0];
                this.#change({ muted, ...(calling.name === before ? {} : { quiet: null }) });
            }
        });
    }
    hush(): void {
        const calling = this.#calling;
        if (calling?.id === undefined)
            return;
        this.#sound?.hush();
        calling.hushing++;
        void this.#client.request(this.#nextId(), { action: 'stop_speaking', call_id: calling.id }).then(() => { calling.hushing--; });
    }
    end(): void {
        const calling = this.#calling;
        if (calling === undefined)
            return;
        this.#hangUp(calling);
        this.#letGo(NONE);
    }
    dismiss(): void {
        if (this.#view.kind === 'over')
            this.#show(NONE);
    }
    /** `calling` ended here, and not by the owner. The broker is told: it would keep the call on, and refuse the next. */
    #over(calling: Calling, detail: string, isHeld = false): void {
        if (calling !== this.#calling)
            return;
        this.#hangUp(calling);
        this.#letGo({ kind: 'over', detail, asked: false, ...(isHeld ? { held: true } : {}) });
    }
    #hangUp(calling: Calling): void {
        if (calling.id !== undefined)
            void this.#client.request(this.#nextId(), { action: 'end_call', call_id: calling.id });
    }
    #letGo(view: CallView): void {
        const isEarly = view.kind === 'over' && !view.asked && this.#view.kind === 'on' && this.#view.phase === 'getting_ready';
        this.#calling = undefined;
        this.#sound?.close();
        this.#show(isEarly ? { ...view, detail: `${view.detail} ${UNHEARD}` } : view);
    }
    #change(change: Partial<Extract<CallView, {
        kind: 'on';
    }>>): void {
        if (this.#view.kind === 'on')
            this.#show({ ...this.#view, ...change });
    }
    #show(view: CallView): void {
        this.#view = view;
        this.#publish();
    }
}
