// What the owner sends while a choice of a model is on its way: it waits, so
// that the model that answers it is the one the page says. Messages wait in
// the outbox, where they can still be changed, and whatever else would start
// the agent at the client (`LiveClient.hold`). Once the choice is taken they go
// by themselves, in order; when it isn't, their words are back in the message
// box with why, and nothing is sent to a model the owner didn't mean. So they
// are when the conversation they were written for may not be the open one, as
// far as the app can tell (`fitOf` in `conversations.ts`).
import type { AppContext } from '../../app/context.js';
import { modelAsked, watchAsked } from '../settings/model-asking.js';
import type { ModelAsked, ModelEnded } from '../settings/model-asking.js';
import { THINKING } from '../../session/model.js';
import type { Reasoning } from '../../session/model.js';
import type { ConversationPort } from '../../session/conversations.js';
import type { ChatDelivery, SentBack } from './delivery.js';
/** `name`, and how hard it thinks when that isn't left to it. */
export function modelWords(name: string, level: Reasoning): string {
    return level === 'provider-default' ? name : `${name} · ${level === 'disabled' ? 'thinking off' : level === 'max' ? 'max' : THINKING[level]}`;
}
/** What the choice that's on its way changes to: what will answer the next message. */
export function changingTo({ to, thinks }: ModelAsked): string {
    return `Changing to ${thinks === null ? to : modelWords(to, thinks)}…`;
}
/** What's back in a chat's message box, and why. */
interface Returned {
    readonly text: string;
    readonly why: string;
}
const sentBack = new WeakMap<ChatDelivery, Map<string, Returned>>();
/** Why what was sent in the chat in view is in its message box again: for as long as it's there as it was, and not sent again. */
export function whySentBack(ctx: Pick<AppContext, 'delivery' | 'ui' | 'tray'>): string | null {
    const { chatId, draft, attachmentNames } = ctx.ui;
    const returned = sentBack.get(ctx.delivery)?.get(chatId);
    if (returned === undefined)
        return null;
    // What's written beside it since changes nothing.
    const isThere = returned.text === '' ? attachmentNames.length > 0 : draft.includes(returned.text);
    if (isThere && ctx.tray?.holdsBox(chatId) !== true)
        return returned.why;
    sentBack.get(ctx.delivery)?.delete(chatId);
    return null;
}
type Box = Pick<AppContext, 'delivery' | 'ui' | 'recoverComposer' | 'toast' | 'tray'>;
/** Says in the chat's box why its message is there again, and elsewhere that it is. */
function sayBack({ delivery, toast }: Pick<Box, 'delivery' | 'toast'>, { chatId, text }: Pick<SentBack, 'chatId' | 'text'>, why: string, isTold: boolean): void {
    const notes = sentBack.get(delivery) ?? new Map<string, Returned>();
    sentBack.set(delivery, notes.set(chatId, { text, why: `Your message is back here, unsent: ${why}` }));
    if (!isTold)
        toast('Your message wasn’t sent. It’s in its message box, with why.', true);
}
/** Whether the owner sees the chat's box, which says so itself. */
const sees = ({ ui }: Pick<Box, 'ui'>, chatId: string): boolean => ui.route === 'chat' && ui.chatId === chatId;
/** Puts what was taken out of the outbox in the chats' boxes, each with why. */
function giveBack(app: Box, back: readonly SentBack[]): void {
    for (const one of back) {
        // Of another chat than the one that's open, the box says so itself.
        const isWithOther = app.tray?.makeRoom(one.chatId) === true;
        sayBack(app, one, isWithOther ? `${one.why} What was on its way from this box wasn’t sent either.` : one.why, app.ui.route === 'chat' || app.ui.chatId !== one.chatId);
        app.recoverComposer(one.chatId, one.text, one.files);
    }
}
/** Says why one that never left its box isn't sent, unless what's put there with it (`back`) says so. */
function sayBoxed(app: Box, boxed: Pick<SentBack, 'chatId' | 'text'> | null, back: readonly SentBack[], why: string): void {
    if (boxed !== null)
        sayBack(app, boxed, why, back.some(one => one.chatId === boxed.chatId) || sees(app, boxed.chatId));
}
const MOVED = 'a new conversation was asked for before it went.';
/** `port`, for the owner's own press: a message still waiting was written before it, and is back in its box. What's sent after it is for the one it makes. */
export function conversationsFor(app: Box, port: ConversationPort): ConversationPort {
    return {
        start: async (...asks) => {
            const [chatId] = asks;
            // Nothing is asked for without a connection: the open one goes on.
            if (app.delivery.connection.kind !== 'ready')
                return await port.start(...asks);
            const boxed = app.tray?.newAsked(chatId) ?? null;
            const { asked, back } = app.delivery.newAsked(chatId, MOVED);
            sayBoxed(app, boxed, back, MOVED);
            giveBack(app, back);
            asked.answer = await port.start(...asks);
            return asked.answer;
        },
    };
}
/** Has `app`'s messages wait for a choice of a model, until what's returned is called. `said` tells who hears the page, and is never drawn anew; `draw` draws the page. */
export function waitForModel(app: Box & Pick<AppContext, 'model'>, said: {
    textContent: string | null;
}, draw: () => void): () => void {
    const { delivery } = app;
    delivery.choosing = () => modelAsked(app.model) !== null;
    delivery.returned = back => { giveBack(app, back); };
    return watchAsked((ended: ModelEnded | null) => {
        const asked = modelAsked(app.model);
        const words = asked === null ? '' : `${changingTo(asked)} What you send meanwhile waits for it.`;
        // The same words put there again would be said again.
        if (said.textContent !== words)
            said.textContent = words;
        if (ended !== null) {
            const why = `your change of model wasn’t confirmed. ${ended.said}`;
            // First: words put above one that holds its box would change it.
            const boxed = delivery.boxEnded(ended.isTaken);
            const back = delivery.choiceEnded(ended.isTaken ? null : why);
            sayBoxed(app, boxed, back, why);
            giveBack(app, back);
        }
        draw();
    });
}
