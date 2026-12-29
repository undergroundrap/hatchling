// A call with the agent: the owner talks, and hears the answers in the main
// chat read out (WO-049). What's heard becomes a message of theirs in the
// broker, never here, so no page or automation can put words in their mouth.
// Optional frontend capability: only a live install has it. NOT an addition to
// the frozen wire protocol.
/** What a call that's on is doing. */
export type CallPhase = 'microphone' | 'starting' | 'getting_ready' | 'listening' | 'working' | 'speaking';
/** The call, as the page shows it. */
export type CallView = {
    readonly kind: 'none';
} | {
    readonly kind: 'on';
    readonly phase: CallPhase;
    readonly muted: boolean;
    /** Words that were heard and not sent, empty if none could be made out: untrusted text, shown as text. Null once something is sent. */
    readonly unsent: string | null;
    /** When it began to get ready, by this page's clock, and how long that took the last time, null if that isn't known. Both in milliseconds. */
    readonly ready?: {
        readonly since: number;
        readonly usual: number | null;
    };
    /** The microphone's name, as the browser has it, once it has given sound for a while and nothing as loud as a voice, else null. Untrusted text, shown as text. */
    readonly quiet?: string | null;
} | {
    /** It ended, or never started, and not by a button: why, and whether the owner's own words ended it. */
    readonly kind: 'over';
    readonly detail: string;
    readonly asked: boolean;
    /** The app held it back, for what `detail` says: that may be over since. */
    readonly held?: true;
};
export interface CallPort {
    /** Whether a call may be made in `chatId`: the main chat alone. */
    takes(chatId: string): boolean;
    current(): CallView;
    /** How loud it is now, from 0 to 1: what's read out while it speaks, what the microphone hears while it gets ready or listens, and otherwise nothing. */
    level(): number;
    /** Asks for the microphone, then starts a call, unless one is on. */
    start(): void;
    /** Muted, the microphone is let go of, and the agent hears silence. */
    mute(muted: boolean): void;
    /** Reads no more of the answer out. The agent's work goes on. */
    hush(): void;
    end(): void;
    /** Lets go of why the last call ended. */
    dismiss(): void;
}
/** What came of asking for the microphone: the browser didn't allow it, or there is none. */
export type Opened = 'open' | 'refused' | 'missing';
/** The computer's microphone and loudspeaker, so a test can stand in for them. */
export interface CallSound {
    /**
     * Asks for the microphone and opens it. `heard` is given its sound, 16,000
     * samples a second, about ten times a second, and silence for as long as
     * what's played can still be heard, which `isBlank` then says; `lost` is called if it stops by
     * itself, or nothing comes from it.
     */
    open(heard: (samples: Int16Array, isBlank: boolean) => void, lost: () => void): Promise<Opened>;
    /** Lets go of the microphone alone: silence comes from it, as often as before. */
    mute(): void;
    /** Asks for it again. */
    unmute(): Promise<Opened>;
    /** Plays `samples`, 24,000 a second, after what's still to be played. */
    play(samples: Int16Array): void;
    /** Plays nothing more of what it was given. */
    hush(): void;
    /** How loud what plays now is, or what the microphone hears, from 0 to 1. Measured as it's asked, and kept nowhere. */
    level(of: 'played' | 'heard'): number;
    /** What the browser calls the microphone that's open, empty if it doesn't say. */
    microphone(): string;
    /** Closes both. The microphone is let go of. */
    close(): void;
}
