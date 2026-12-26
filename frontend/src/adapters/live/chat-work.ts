// What the agent does in each chat, as the broker says it (#1414, WO-078). A
// chat works from when a message in it is to be answered until its run is
// over, and one whose message waits for another chat's run says whose. An
// event with no chat is the main one's.
import type { TurnState } from '../../protocol/models.js';
import type { AgentState } from './protocol/generated.js';
import { MAIN_CHAT, appChat } from './chat-id.js';
/** The avatar and the status line show exactly what the broker reported. */
const TURNS: Readonly<Record<AgentState, TurnState>> = { idle: 'idle', working: 'working', awaiting_approval: 'awaiting', paused: 'interrupted', stalled: 'stalled' };
interface Work {
    state: AgentState;
    waitsFor: string | null;
    /** The chat whose run it waited for before that. It does still, once that run is heard of again and nothing was said of this chat: the end of a wait is. */
    waited: string | null;
    /** The connection was opened again since the agent was last said to be doing anything here. */
    isUnsure: boolean;
    /** It may have been working before that, and may be still. One that was idle is, till a status says otherwise: none is missed. */
    mightWork: boolean;
}
const idle = (): Work => ({ state: 'idle', waitsFor: null, waited: null, isUnsure: false, mightWork: false });
export class ChatWork {
    readonly #chats = new Map([[MAIN_CHAT, idle()]]);
    #of(chatId: string): Work {
        const work = this.#chats.get(chatId) ?? idle();
        this.#chats.set(chatId, work);
        return work;
    }
    /** The broker's status of a chat of its own naming. */
    status(wire: string | null, state: AgentState, waitsFor: string | null): void {
        const chatId = wire === null ? MAIN_CHAT : appChat(wire);
        const work = this.#of(chatId);
        work.state = state;
        work.waitsFor = waitsFor === null ? null : appChat(waitsFor);
        work.waited = null;
        work.isUnsure = false;
        if (work.waitsFor === null)
            this.#heard(chatId, state !== 'idle');
    }
    /** A step of a chat's run: it's at work still, as only one that is takes any. */
    step(wire: string | null): void {
        const chatId = wire === null ? MAIN_CHAT : appChat(wire);
        const work = this.#of(chatId);
        if (work.isUnsure)
            work.state = 'working';
        work.isUnsure = false;
        this.#heard(chatId, true);
    }
    /** The run of `chatId` was heard of: it's on, or it's over. Those that waited for it before the connection was lost do still, or not any more. */
    #heard(chatId: string, isOn: boolean): void {
        for (const work of this.#chats.values()) {
            if (work.waited !== chatId)
                continue;
            work.waited = null;
            if (!isOn)
                continue;
            work.state = 'working';
            work.waitsFor = chatId;
            work.isUnsure = false;
        }
    }
    /** The connection is open again: what the agent was doing is taken from what's heard from now on, as a broker that started again since says nothing of a run it stopped. */
    reopened(): void {
        for (const [chatId, work] of this.#chats) {
            work.mightWork = this.mayWork(chatId);
            work.state = 'idle';
            work.waited = work.waitsFor ?? work.waited;
            work.waitsFor = null;
            work.isUnsure = true;
        }
    }
    /** Whether a run may be on in the chat: one is, or was when the connection was lost, and nothing is heard of it since. */
    mayWork(chatId: string): boolean {
        const work = this.#of(chatId);
        return work.state !== 'idle' || (work.isUnsure && work.mightWork);
    }
    /** Whether a run was on in the chat as the connection was lost, and nothing is heard of it since it's back. */
    isUnheard(chatId: string): boolean {
        return this.#of(chatId).state === 'idle' && this.mayWork(chatId);
    }
    /** The chat whose run it waits for, or did as the connection was lost. */
    waitedFor(chatId: string): string | null {
        const work = this.#of(chatId);
        return work.waitsFor ?? work.waited;
    }
    /** The broker says that no run is on in the chat. */
    nothingOn(chatId: string): void {
        if (this.isUnheard(chatId))
            this.#of(chatId).mightWork = false;
        for (const work of this.#chats.values())
            if (work.waited === chatId)
                work.waited = null;
    }
    turn(chatId: string): TurnState {
        return TURNS[this.#of(chatId).state];
    }
    /** What the agent does in any of the chats that are there, as `isThere` says: the main one's first. */
    any(isThere: (chatId: string) => boolean): TurnState {
        const turns = this.chats().filter(isThere).map(chatId => this.turn(chatId));
        return turns.find(turn => turn !== 'idle') ?? 'idle';
    }
    waitsFor(chatId: string): string | null {
        return this.#of(chatId).waitsFor;
    }
    /** The chats anything is known of. */
    chats(): readonly string[] {
        return [...this.#chats.keys()];
    }
    /** The chat `chatId` is gone. */
    forget(chatId: string): void {
        this.#chats.delete(chatId);
    }
}
