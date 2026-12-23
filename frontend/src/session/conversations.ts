// A new conversation, started by the owner (WO-026). The app's header sends
// it straight to the broker, which gives the agent nothing said before it.
// It is never a Command, so automation can't start one: what the agent is
// given is the owner's to reset.
import type { CommandResult } from '../protocol/models.js';
/** How the broker's notice of a new conversation starts: what came before it isn't carried on from. */
export const NEW_CONVERSATION = 'New conversation.';
export interface ConversationPort {
    /** Start a new conversation in `chatId`: for the idea `idea` on the Ideas page, when the owner started one. */
    start(chatId: string, idea?: string): Promise<CommandResult>;
}
