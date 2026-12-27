// What a separate chat may use of the others (#1494): the list the owner ticks,
// with what each tick gives. Only the owner ticks one, and nothing here says
// what a run is given: Hatchling does, by its own list. A chat's name is the
// owner's text, and only ever that.
import type { AppContext } from '../../app/context.js';
import { SHARED_CHATS } from '../../session/side-chats.js';
import { h } from '../../components/dom.js';
import { relativeChatTime } from './chat-navigation.js';
const MAIN = 'main';
type Chats = Pick<AppContext, 'state' | 'sideChats'>;
/** One the owner can tick, or that stands there with why they can't. */
interface Tickable {
    readonly id: string;
    readonly name: string;
    /** What a tick gives, or why there's none. */
    readonly said: string;
    readonly isSeparate: boolean;
    readonly canBe: boolean;
}
const ALL: Tickable = { id: SHARED_CHATS, name: 'What your shared chats remember', said: 'And what you wrote in all of them. Not your goals.', isSeparate: false, canBe: true };
/** What it costs, said once, where the choice is made. */
const COSTS = 'A page this chat reads could have the agent look in a chat you ticked. Once it has read something from outside, or you pasted in a longer text, the agent asks you before it uses a site, even one you already allow. What this chat remembers from another stays here when you take the tick away.';
/** On a narrow screen the list scrolls by itself only with more chats than this: one scroll in another is hard by touch. */
const MANY = 8;
const NOT_BY_CHAT = 'What Hatchling remembers from one shared chat isn’t told apart from the others, so it doesn’t come with it.';
/** The chats besides `chatId`, the main one first, as the owner's list has them. */
function picksFor(ctx: Chats, chatId: string): readonly Tickable[] {
    const port = ctx.sideChats;
    const chats = ctx.state.chats.filter(chat => chat.id !== chatId).map(chat => ({ ...chat, name: chat.id === MAIN ? 'Main chat' : chat.title }));
    return chats.map(chat => {
        const isSeparate = port?.sharing(chat.id) === 'separate';
        const canBe = !isSeparate || port.uses(chat.id).length === 0;
        // Two of one name are told apart as in the list of chats: by when something was last said there.
        const at = chats.some(other => other !== chat && other.name === chat.name) ? relativeChatTime(chat.updatedAt, ctx.state.clock) : '';
        const said = [
            ...(at === '' ? [] : [at === 'Now' ? 'Active now.' : `Last active ${at} ago.`]),
            ...(canBe ? [isSeparate ? 'What you wrote there, and what’s remembered there.' : 'What you wrote there.'] : ['Can’t be ticked, as it uses other chats itself.']),
            // What it remembers may be from them: nothing of that comes with a chat that shares.
            ...(canBe && isSeparate && port.usedOthers(chat.id) ? ['It may also know things from chats it used before.'] : []),
        ].join(' ');
        return { id: chat.id, name: chat.name, said, isSeparate, canBe };
    });
}
export interface PickList {
    readonly element: HTMLElement;
    /** Draws the list as the chats are now, when that's otherwise than it was, and the ticks as they're in `ticked`. Gives those whose tick had to go, by their names. */
    draw(): readonly string[];
}
/** The list for the chat `chatId`: what's in `ticked` is ticked, and `changed` is told of each press. */
export function pickList(ctx: Chats, chatId: string, ticked: Set<string>, changed: () => void): PickList {
    const list = h('div', { class: 'chat-picks-list', tabindex: -1, role: 'group', 'aria-label': 'What this chat may use' });
    const element = h('fieldset', { class: 'chat-picks', 'aria-describedby': 'chat-picks-costs' }, h('legend', {}, 'This chat may use'), list, h('p', { class: 'text-small muted', id: 'chat-picks-costs' }, COSTS));
    let shown = '', names = new Map<string, string>();
    const row = ({ id, name, said, canBe }: Tickable): HTMLElement => {
        const box = h('input', { type: 'checkbox', id: `chat-pick-${id}`, value: id, disabled: !canBe });
        box.addEventListener('change', () => {
            if (box.checked)
                ticked.add(id);
            else
                ticked.delete(id);
            changed();
        });
        return h('label', { class: 'sharing-option' }, box, h('span', {}, h('strong', {}, name), h('span', { class: 'text-small muted' }, said)));
    };
    const group = (id: string, title: string, rows: readonly Tickable[], ...more: HTMLElement[]): HTMLElement[] => rows.length === 0 ? [] : [h('div', { class: 'chat-picks-group', role: 'group', 'aria-labelledby': id }, h('p', { id, class: 'chat-picks-title' }, title), ...more, ...rows.map(row))];
    const draw = (): readonly string[] => {
        const picks = picksFor(ctx, chatId);
        const gone = [...ticked].filter(id => id !== SHARED_CHATS && !picks.some(pick => pick.id === id && pick.canBe));
        const lost = gone.map(id => names.get(id)).filter(name => name !== undefined);
        for (const id of gone)
            ticked.delete(id);
        const now = JSON.stringify(picks);
        if (now !== shown) {
            shown = now;
            names = new Map(picks.map(({ id, name }) => [id, name]));
            const on = list.contains(document.activeElement) ? document.activeElement?.id : undefined;
            const { scrollTop } = list;
            list.replaceChildren(row(ALL), ...group('chat-picks-shared', 'Single shared chats', picks.filter(pick => !pick.isSeparate), h('p', { class: 'text-small muted' }, NOT_BY_CHAT)), ...group('chat-picks-separate', 'Separate chats', picks.filter(pick => pick.isSeparate)));
            list.classList.toggle('is-long', picks.length > MANY);
            list.scrollTop = scrollTop;
            // The keyboard stays on what it was on, or at the list when that's gone.
            if (on !== undefined)
                (list.querySelector<HTMLElement>(`#${CSS.escape(on)}:enabled`) ?? list).focus({ preventScroll: true });
        }
        for (const box of list.querySelectorAll<HTMLInputElement>('input'))
            box.checked = ticked.has(box.value);
        return lost;
    };
    return { element, draw };
}
