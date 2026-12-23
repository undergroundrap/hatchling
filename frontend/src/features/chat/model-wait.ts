// What the owner sends while a choice of a model is on its way: it waits, so
// that the model that answers it is the one the page says. Messages wait in
// the outbox, where they can still be changed, and whatever else would start
// the agent at the client (`LiveClient.hold`). Once the choice is taken they go
// by themselves, in order; when it isn't, their words are back in the message
// box with why, and nothing is sent to a model the owner didn't mean.
import type { AppContext } from '../../app/context.js';
import { modelAsked, watchAsked } from '../settings/model-asking.js';
import type { ModelAsked, ModelEnded } from '../settings/model-asking.js';
import { THINKING } from '../../session/model.js';
import type { Reasoning } from '../../session/model.js';
import type { ChatDelivery } from './delivery.js';
/** `name`, and how hard it thinks when that isn't left to it. */
export function modelWords(name: string, level: Reasoning): string {
    return level === 'provider-default' ? name : `${name} · ${level === 'disabled' ? 'thinking off' : level === 'max' ? 'max' : THINKING[level]}`;
}
/** What the choice that's on its way changes to: what will answer the next message. */
export function changingTo({ to, thinks }: ModelAsked): string {
    return `Changing to ${thinks === null ? to : modelWords(to, thinks)}…`;
}
/** Why a chat's words are back in its message box, while they're there. */
const sentBack = new WeakMap<ChatDelivery, Map<string, string>>();
/** Why what was sent in the chat in view is in its message box again: nothing once the box is empty, or another choice sets out. */
export function whySentBack(ctx: Pick<AppContext, 'delivery' | 'ui'>): string | null {
    const { chatId, draft, attachmentNames } = ctx.ui;
    if (draft.trim() === '' && attachmentNames.length === 0)
        sentBack.get(ctx.delivery)?.delete(chatId);
    return sentBack.get(ctx.delivery)?.get(chatId) ?? null;
}
/** Has `app`'s messages wait for a choice of a model, until what's returned is called. `said` tells who hears the page, and is never drawn anew; `draw` draws the page. */
export function waitForModel(app: Pick<AppContext, 'delivery' | 'model' | 'recoverComposer'>, said: {
    textContent: string | null;
}, draw: () => void): () => void {
    const { delivery } = app;
    const back = new Map<string, string>();
    sentBack.set(delivery, back);
    delivery.choosing = () => modelAsked(app.model) !== null;
    return watchAsked((ended: ModelEnded | null) => {
        const asked = modelAsked(app.model);
        const words = asked === null ? '' : `${changingTo(asked)} What you send meanwhile waits for it.`;
        // The same words put there again would be said again.
        if (said.textContent !== words)
            said.textContent = words;
        if (ended === null)
            back.clear();
        else
            for (const { chatId, text, files } of delivery.choiceEnded(ended.isTaken)) {
                back.set(chatId, `Your message is back here, unsent: your change of model wasn’t confirmed. ${ended.said}`);
                app.recoverComposer(chatId, text, files);
            }
        draw();
    });
}
