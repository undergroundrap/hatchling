import type { AppState, DeepReadonly, Message } from '../protocol/models.js';
import { splitAgentBubbles } from '../protocol/rules.js';
/** What each message was last split into: a page asks for all of them many times as it's drawn (#1407). */
const split = new WeakMap<Message, {
    readonly text: string;
    readonly parts: readonly string[];
}>();
function bubbles(message: Message & {
    text: string;
}): readonly string[] {
    const was = split.get(message);
    if (was?.text === message.text)
        return was.parts;
    const parts = splitAgentBubbles(message.text);
    split.set(message, { text: message.text, parts });
    return parts;
}
/** Normalize the scripted text convention into ordinary message rows at the adapter seam.
 * A live adapter maps its authoritative content into these same UI records; it need not use this token.
 */
export function presentationSnapshot(state: AppState): DeepReadonly<AppState> {
    const messages: Message[] = state.messages.flatMap((message): Message[] => {
        if (message.kind !== 'text' || message.role !== 'agent')
            return [message];
        return bubbles(message).map((text, index): Message => ({ ...message, id: index === 0 ? message.id : `${message.id}:bubble:${index}`, text, reaction: index === 0 ? message.reaction : null }));
    });
    return { ...state, messages };
}
