// The ids of chats, the broker's and the app's: a side chat's are the same (WO-078).
/** The main chat's id: always present, whatever the history holds. */
export const MAIN_CHAT = 'main';
/** The broker's local channel, which the app shows as its main chat. */
export const BROKER_MAIN_CHAT = 'local';
/** The app's chat for a chat id the broker sent. */
export function appChat(wire: string): string {
    return wire === BROKER_MAIN_CHAT ? MAIN_CHAT : wire;
}
/** The broker's chat id for one of the app's chats. */
export function wireChat(app: string): string {
    return app === MAIN_CHAT ? BROKER_MAIN_CHAT : app;
}
