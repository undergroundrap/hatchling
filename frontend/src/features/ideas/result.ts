// Where "Open result" on an idea takes the owner: the answer in their chat,
// while the app has it. A chat is cleared and Activity keeps only so much, so
// neither may be there: the owner is told so, never left with a dead press. As
// the app connects, what the chat holds is still on its way, and nothing says
// when all of it has come: so what's said is what is so now, never that it's gone.
import type { IdeasPort } from '../../session/ideas.js';
/** What's said when the chat hasn't the answer, and Activity has the run. */
export const ONLY_THE_RUN = 'That answer isn’t in your chat now. This is the run that gave it.';
/** What's said when the app has neither. */
export const NOTHING_KEPT = 'That answer isn’t in the app now. If your chat is still loading, try again in a moment.';
/** What opening a result uses of the app. */
export interface ResultApp {
    readonly ideas: IdeasPort | undefined;
    readonly state: {
        readonly threads: readonly {
            readonly id: string;
        }[];
    };
    readonly ui: {
        contextOpen: boolean;
    };
    navigate(route: 'chat', chatId: string): void;
    showMessage(id: string): HTMLElement | null;
    openThread(id: string): void;
    toast(message: string, error?: boolean): void;
}
/** Whether the idea `id` has a result to open: Hatchling named the run that answered it. */
export function hasResult(app: Pick<ResultApp, 'ideas'>, id: string): boolean {
    return (app.ideas?.answer(id) ?? null) !== null;
}
/** Takes the owner to the answer to the idea `id`: in the chat, or else its run in Activity, or else says it isn't there. */
export function openResult(app: ResultApp, id: string): void {
    const answer = app.ideas?.answer(id) ?? null;
    if (answer?.message) {
        // Where the side panel lies over the chat, it would hide the answer.
        app.ui.contextOpen = innerWidth > 1100 && app.ui.contextOpen;
        app.navigate('chat', answer.message.chatId);
        const row = app.showMessage(answer.message.id);
        // Its mark lasts; how it comes is seen once.
        row?.classList.add('is-found');
        row?.scrollIntoView({ block: 'start', behavior: 'instant' });
        row?.focus({ preventScroll: true });
        return;
    }
    const record = answer?.record ?? null;
    if (record !== null && app.state.threads.some(thread => thread.id === record)) {
        app.toast(ONLY_THE_RUN);
        app.openThread(record);
        return;
    }
    app.toast(NOTHING_KEPT, true);
}
