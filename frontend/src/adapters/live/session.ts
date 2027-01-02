// Sending chat messages, through the UI's existing delivery surface
// (ChatSessionPort). A send becomes the typed `send_message` action under the
// UI's own request id, so a retried request is never sent twice. Delivery is
// what the broker said: accepted with the message's id, refused with a
// reason, or unknown when no answer came. A timeout is never a rejection.
import type { ChatSessionPort, ChatSessionSnapshot, DeliveryOutcome, SendRequest } from '../../session/chat-session.js';
import { MOST_MESSAGE, overBy } from '../../session/limits.js';
import type { ChatBook } from './chat.js';
import { wireChat } from './chat-id.js';
import type { LiveClient, Refusal } from './client.js';
import type { UiAction } from './protocol/generated.js';
const REFUSALS: Readonly<Record<Refusal, string>> = {
    not_connected: 'Hatchling is not connected to its broker, so the message was not sent.',
    bad_request: 'Hatchling could not read the message, so it was not sent.',
    unavailable: 'Hatchling cannot take messages right now, so it was not sent.',
    not_granted: 'This connection is not allowed to send messages, so it was not sent.',
};
const UNCONFIRMED: DeliveryOutcome = { state: 'unknown', detail: 'Hatchling has not confirmed this message. Check the conversation before sending it again.' };
/** Why a message is back in its box, in the middle of a sentence. */
const WRITTEN_APART = 'you wrote it while this chat was separate, and this chat shares its memory now. Send it again if you want it here.';
export class LiveChatSession implements ChatSessionPort {
    readonly #client: LiveClient;
    readonly #chats: ChatBook;
    readonly #latest: (artifactId: string) => number | undefined;
    readonly #sends = new Map<string, Promise<DeliveryOutcome>>();
    #wasCaughtUp = false;
    /** `latest` names an artifact's newest revision, which is the one an attachment sends. */
    constructor(client: LiveClient, chats: ChatBook, latest: (artifactId: string) => number | undefined) {
        this.#client = client;
        this.#chats = chats;
        this.#latest = latest;
        client.subscribe(() => { this.#wasCaughtUp ||= client.caughtUp(); });
    }
    /** What came over an earlier connection is here still. */
    caughtUp(): boolean {
        return this.#wasCaughtUp;
    }
    isAllIn(): boolean | null {
        return this.#client.caughtUp() ? this.#client.hasKept() : null;
    }
    /** No history-loading states yet: history arrives as events, after the connection opens. */
    getSnapshot(): ChatSessionSnapshot {
        return { connection: this.#client.connection(), histories: {} };
    }
    subscribe(listener: () => void): () => void {
        return this.#client.subscribe(listener);
    }
    /** One outcome per request id: a repeated request gets the first outcome, but for one that wasn't taken, which is sent again when the owner has it tried again. */
    send(request: SendRequest): Promise<DeliveryOutcome> {
        const prior = this.#sends.get(request.id);
        if (prior !== undefined)
            return prior;
        const outcome = this.#send(request);
        this.#sends.set(request.id, outcome);
        void outcome.then(({ state }) => {
            if (state === 'rejected')
                this.#sends.delete(request.id);
        });
        return outcome;
    }
    /** What became of a request. With no way to ask the broker yet, an unanswered one stays unknown. */
    async checkDelivery(requestId: string): Promise<DeliveryOutcome> {
        return await this.#sends.get(requestId) ?? UNCONFIRMED;
    }
    /** Ask again for every event since the last one applied. */
    retryHistory(): Promise<void> {
        this.#client.resync();
        return Promise.resolve();
    }
    reconnect(): Promise<void> {
        this.#client.connect();
        return Promise.resolve();
    }
    async #send(request: SendRequest): Promise<DeliveryOutcome> {
        const command = request.command;
        if (!this.#chats.mayHave(command.chatId))
            return { state: 'rejected', detail: 'This chat was deleted, so nothing was sent.' };
        let action: UiAction;
        if (command.type === 'chat.attach') {
            const revision = this.#latest(command.artifactId);
            if (revision === undefined)
                return { state: 'rejected', detail: 'This file is no longer available to send.' };
            action = { action: 'attach_artifact', chat_id: wireChat(command.chatId), artifact_id: command.artifactId, revision };
        }
        else {
            // The message box says so before it's sent: this is for what comes another way.
            const by = overBy(command.text, MOST_MESSAGE);
            if (by !== null)
                return { state: 'rejected', detail: `This message is too long, by about ${by}, so it was not sent. Edit it to shorten it.` };
            action = { action: 'send_message', chat_id: wireChat(command.chatId), text: command.text, ...(request.shares ? { memory: request.shares } : {}) };
        }
        const reply = await this.#client.request(request.id, action);
        if (reply.kind === 'unsent' && reply.isShared === true)
            return { state: 'rejected', detail: WRITTEN_APART, isBack: true };
        if (reply.kind === 'unsent')
            return { state: 'rejected', detail: reply.detail };
        if (reply.kind === 'unknown')
            return { state: 'unknown', detail: reply.detail };
        switch (reply.result.result) {
            case 'message_accepted':
                return { state: 'accepted', messageId: reply.result.message_id };
            case 'refused':
                return { state: 'rejected', detail: REFUSALS[reply.result.reason] };
            case 'decided':
            case 'decision_rejected':
            case 'chats':
            case 'conversation_started':
            case 'schedule':
            case 'schedule_change':
            case 'schedule_script':
            case 'schedule_runs':
            case 'schedule_run_stopped':
            case 'schedule_run_over':
            case 'schedule_notes':
            case 'schedule_note_cleared':
            case 'schedule_note_not_cleared':
            case 'setup':
            case 'paused':
            case 'resumed':
            case 'away':
            case 'grants':
            case 'skill':
            case 'artifact_opened':
            case 'artifact_shared':
            case 'share_refused':
            case 'artifact_saved':
            case 'file_refused':
            case 'artifact_refused':
            case 'control_accepted':
            case 'control_refused':
            case 'browser_stopped':
            case 'run_stopped':
            case 'nothing_to_stop':
            case 'nothing_to_continue':
            case 'input_done':
            case 'input_failed':
            case 'signed_in_kept':
            case 'profiles':
            case 'sign_ins':
            case 'usage':
            case 'model':
            case 'feed':
            case 'suggestions':
            case 'review':
            case 'runs':
            case 'goals':
            case 'memory':
            case 'said':
            case 'skills':
            case 'decisions':
            case 'covered':
            case 'code_taken':
            case 'code_declined':
            case 'code_refused':
            case 'file_in_begun':
            case 'file_in_part_taken':
            case 'file_in_placed':
            case 'file_in_waits':
            case 'file_answered':
            case 'file_in_refused':
            case 'inbox':
            case 'waiting_files':
            case 'inbox_file_removed':
            case 'library':
            case 'file_out_begun':
            case 'file_out_part_read':
            case 'file_out_refused':
            case 'library_file_removed':
            case 'folder':
            case 'folder_file_out_begun':
            case 'call_started':
            case 'call_taken':
            case 'call_refused':
                return UNCONFIRMED;
        }
    }
}
