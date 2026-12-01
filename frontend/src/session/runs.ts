// What a run's model saw and said, turn by turn, as the broker forwarded it
// (WO-060): read from the broker's sealed trace, for the owner alone, and shown
// in the run's evidence. Every word in it is the model's or its tools', never
// the broker's: the view shows it as inert text.
/** One message the run sent the model, as it was sent. */
export interface ModelMessage {
    /** Who it's from: `system`, `user` or `tool`. */
    readonly role: string;
    /** Its words, as sent. */
    readonly text: string;
}
/** One tool call the model asked for. */
export interface ModelToolCall {
    readonly name: string;
    /** Its arguments, as the model wrote them. */
    readonly arguments: string;
}
/** One model call of the run. */
export interface ModelTurn {
    /** Its place in the run, from 1. */
    readonly number: number;
    /** How it ended, in the page's words. */
    readonly outcome: string;
    /** How long it took, in whole seconds. */
    readonly seconds: number;
    /** Whether its bodies were kept: a call past the trace's bounds is noted without them. */
    readonly kept: boolean;
    /** What this call sent that the one before didn't, the model's own earlier replies left out. */
    readonly sent: readonly ModelMessage[];
    /** How many tools it was offered. */
    readonly tools: number;
    /** What the model thought before it answered, shown apart from its answer. */
    readonly thinking: string;
    /** Its answer. */
    readonly answer: string;
    readonly toolCalls: readonly ModelToolCall[];
    /** A body that couldn't be read, in the page's words; empty when both read. */
    readonly unread: string;
}
/** A run's trace as last read: not yet, being read, kept by none, couldn't be, or its turns. */
export type ModelTrace = {
    readonly kind: 'unread';
} | {
    readonly kind: 'loading';
    /** How far it got, in the page's words. */
    readonly progress: string;
} | {
    readonly kind: 'none';
    readonly detail: string;
} | {
    readonly kind: 'failed';
    readonly detail: string;
} | {
    readonly kind: 'read';
    readonly turns: readonly ModelTurn[];
};
export interface RunsPort {
    /** Whether the activity thread `threadId` is a run that may have a trace. */
    has(threadId: string): boolean;
    current(threadId: string): ModelTrace;
    /** Read the thread's run's trace, or read it again. */
    load(threadId: string): void;
}
