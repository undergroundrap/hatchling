// Chats and their messages from `chat_message` events . A message's
// id is stable across replays, so a replayed message replaces itself rather
// than appearing twice. Message text is untrusted, and kept as it was
// written, so code in it is copied whole: the chat view draws a live text
// message with no link in it (features/chat/code-block.ts). System notices
// render as plain text.
import type { Chat, Message } from '../../protocol/models.js';
import type { ActivityEvent, AnsweredIn, ChatMessage, FileOffered, FileWithheld, FolderOffered, SideChatView, UiEventBody } from './protocol/generated.js';
import type { IdeaAnswer } from '../../session/ideas.js';
import type { ChatSharing } from '../../session/side-chats.js';
import { trailLine } from './activity.js';
import { MAIN_CHAT, appChat } from './chat-id.js';
/** A file sent in a chat . */
export type Attachment = Extract<UiEventBody, {
    readonly kind: 'attachment';
}>;
import type { FileHeld, FileIn } from './inbox.js';
import { NEW_CONVERSATION, STARTS_AFRESH } from '../../session/conversations.js';
import { SECRET_SUFFIX, isInboxName, isLibraryName, sizeWords } from '../../session/inbox.js';
import { clockTime } from './text.js';
/** What marks a message the owner said in a call: its words are what their voice was heard as (WO-049). */
export const SAID = 'Said in a call';
function message(entry: ChatMessage, at: string): Message {
    const base = { id: entry.message_id, chatId: appChat(entry.chat_id), time: clockTime(at), source: null, reaction: null };
    switch (entry.author) {
        case 'user':
            return { ...base, source: entry.spoken === true ? SAID : null, kind: 'text', role: 'user', text: entry.text };
        case 'agent':
            return { ...base, kind: 'text', role: 'agent', text: entry.text };
        case 'system':
            return { ...base, kind: 'notice', role: 'agent', text: entry.text, evidenceId: null };
    }
}
/** What the chat asks first under the last answer, when its run stopped at a limit (#531): steps, room, time or tokens. */
export const GOING_ASK = 'The agent stopped before it finished. Have it carry on from where it stopped?';
/** The one choice it offers. */
export const GOING = 'Keep going';
/** How the offer to carry on is named, after the answer it is under. */
const GOING_SUFFIX = ':going';
/** What the chat asks after that one. */
export const OR_KEEP_ASK = 'Or keep what you asked for later, on your Ideas page?';
/** What the chat asks under an earlier answer whose run stopped at a limit (#878). */
export const KEEP_ASK = 'The agent stopped before it finished. Keep what you asked for later, on your Ideas page?';
/** The one choice it offers. */
export const KEEP = 'Keep for later';
/** How the offer to keep is named, after the answer it is under. */
const KEEP_SUFFIX = ':keep';
/** What the chat offers under Hatchling's notice of a memory it kept automatically (WO-057). */
export const FORGET_ASK = 'Not right? Forget it, and the agent isn’t given it from your next message on.';
/** The one choice it offers. */
export const FORGET = 'Forget it';
/** How the offer to forget is named, after the notice it is under. */
const FORGET_SUFFIX = ':forget';
/** What the chat offers under the notice of a lasting wish that took an older one's place (WO-081). */
export const BACK_ASK = 'Do you want the older one too? Bring it back, and both are kept.';
/** The one choice it offers. */
export const BACK = 'Bring the older one back';
/** How the offer to bring one back is named, after the notice it is under. */
const BACK_SUFFIX = ':back';
/** What the chat says of a file kept from the agent till the owner's yes, by what became of it: what was so then, as the card beside it says what's so now. */
const HELD_WORDS: Readonly<Record<FileHeld['state'], string>> = {
    waits: 'You gave Hatchling a file, and it asked for your yes before the agent gets it.',
    let_go: 'The agent wasn’t given a file of yours. Hatchling’s copy is deleted.',
    unconfirmed: 'You said yes to a file, and it isn’t known whether the agent got it. The Library, under Given to the agent, lists what it has.',
};
/** What the owner is told of a file given that holds a secret Hatchling keeps. */
/** Why a file the agent tried to give was withheld. */
export const WITHHELD = 'it holds a secret Hatchling keeps. Giving files is off for this conversation; a new conversation turns it back on.';
export const HOLDS_SECRET = 'This file holds a secret Hatchling keeps, or it couldn’t be checked. Hatchling may read what’s in it, and with a hosted model, so may the model’s provider. Removing it from the agent’s inbox stops later reads; it can’t undo one already made.';
/** A run's record, as the line under the answer it wrote. */
interface Trail {
    readonly threadId: string;
    /** The line, as each chat it names is `called` now. */
    readonly line: (called: (chatId: string) => string) => string;
}
/** The side chats, as the broker lists them. */
interface SideChatsThere {
    /** Them, the one opened last first. */
    chats(): readonly SideChatView[];
    has(chatId: string): boolean;
    mayHave(chatId: string): boolean;
    /** What a chat shares, when it's listed. */
    sharing(chatId: string): ChatSharing | null;
    /** What a chat is called in a sentence, there or gone. */
    called(chatId: string): string;
}
/** The conversations, built from chat events in sequence order. */
export class ChatBook {
    /** The side chats there are (WO-078). What's said in any other is kept till the list says there's none, and not shown. */
    readonly #sides: SideChatsThere;
    /** When something was last said in each chat. */
    readonly #updated = new Map<string, string>();
    /** The chats where something was said that the owner hasn't seen. */
    readonly #unread = new Set<string>();
    readonly #messages = new Map<string, Message>();
    /** The files that waited for the owner's yes, by their message. */
    readonly #waited = new Set<string>();
    /** The run that wrote each answer, by its cell id, as the broker said. */
    readonly #runs = new Map<string, string>();
    /** Each run's record, by its cell id. */
    readonly #trails = new Map<string, Trail>();
    /** The run behind each answer that ran out of steps, by the answer's id. */
    readonly #unfinished = new Map<string, string>();
    /** What the owner said and runs answered in each chat, in order: only the last answer to them can be carried on from there. */
    readonly #said = new Map<string, string[]>();
    /** Whether each run answered the owner, by its record: a schedule's answers nobody. */
    readonly #isAnswer = new Map<string, boolean>();
    /** The answers the owner had the agent carry on from. */
    readonly #going = new Set<string>();
    /** The runs whose unfinished asks the owner kept. */
    readonly #kept = new Set<string>();
    /** The memory each of Hatchling's notices says it kept automatically, by the notice's id: the broker's word. */
    readonly #remembered = new Map<string, string>();
    /** The memories the owner forgot from the chat. */
    readonly #forgotten = new Set<string>();
    /** The older wish each of Hatchling's notices says a newer one took the place of, by the notice's id: the broker's word. */
    readonly #older = new Map<string, string>();
    /** The older wishes the owner brought back from the chat. */
    readonly #broughtBack = new Set<string>();
    constructor(sides: SideChatsThere) {
        this.#sides = sides;
    }
    /** Apply one message, at its event's time. One that `isNews`, and that wasn't here before, is unread until its chat is seen: what the owner said themselves isn't. */
    apply(entry: ChatMessage, at: string, isNews = false): void {
        const chatId = appChat(entry.chat_id);
        this.#updated.set(chatId, at);
        if (isNews && entry.author !== 'user' && !this.#messages.has(entry.message_id))
            this.#unread.add(chatId);
        this.#messages.set(entry.message_id, message(entry, at));
        if (entry.author === 'user' || typeof entry.run === 'string')
            this.#said.set(chatId, [...this.#said.get(chatId) ?? [], entry.message_id]);
        if (entry.author === 'system' && entry.text.startsWith(NEW_CONVERSATION))
            this.settled(chatId);
        if (entry.author === 'system' && entry.text.startsWith(STARTS_AFRESH))
            this.#startedAfresh(chatId);
        if (entry.author === 'system' && typeof entry.remembered === 'string')
            this.#remembered.set(entry.message_id, entry.remembered);
        if (entry.author === 'system' && typeof entry.brings_back === 'string')
            this.#older.set(entry.message_id, entry.brings_back);
        if (entry.author === 'agent' && typeof entry.run === 'string') {
            this.#runs.set(entry.message_id, entry.run);
            // The broker's word that its run stopped at a limit: the owner may keep what they asked.
            if (entry.out_of_steps === true)
                this.#unfinished.set(entry.message_id, entry.run);
        }
    }
    /** The owner saw the chat `chatId`. Returns whether it was unread. */
    read(chatId: string): boolean {
        return this.#unread.delete(chatId);
    }
    /** The chat `chatId` is gone, and so is what was said in it. */
    forget(chatId: string): void {
        for (const [id, said] of this.#messages)
            if (said.chatId === chatId) {
                this.#messages.delete(id);
                this.#runs.delete(id);
                this.#unfinished.delete(id);
            }
        this.#updated.delete(chatId);
        this.#unread.delete(chatId);
        this.#said.delete(chatId);
    }
    /** The chat the message `id` was said in: the main one, when it isn't here. */
    chatOf(id: string): string {
        return this.#messages.get(id)?.chatId ?? MAIN_CHAT;
    }
    /** The run that wrote the answer `id`, by its cell id; none for any other message. */
    runOf(id: string): string | undefined {
        return this.#runs.get(id);
    }
    /** The answer `answered` names, while its chat has it, and its run's record: the messages the broker sent alone say so. */
    answerIn(answered: AnsweredIn): Omit<IdeaAnswer, 'loading'> {
        const chatId = appChat(answered.chat_id);
        const id = !this.has(chatId) ? undefined : [...this.#runs].filter(([message, run]) => run === answered.run && this.#messages.get(message)?.chatId === chatId).at(-1)?.[0];
        return { message: id === undefined ? null : { id, chatId }, record: this.#trails.get(answered.run)?.threadId ?? null };
    }
    /** The runs whose answers the chat shows. */
    runsShown(): ReadonlySet<string> {
        return new Set(this.#runs.values());
    }
    /** The answer an offer to carry on is under, by the offer's id; none for any other message, or once it's taken or past. */
    continuable(id: string): string | undefined {
        const answer = id.endsWith(GOING_SUFFIX) ? id.slice(0, -GOING_SUFFIX.length) : undefined;
        return answer !== undefined && this.#mayGoOn(answer) && !this.#going.has(answer) ? answer : undefined;
    }
    /** The owner has the agent carry on from `answer`, or, when that wasn't taken, hasn't. */
    going(answer: string, taken: boolean): void {
        if (taken)
            this.#going.add(answer);
        else
            this.#going.delete(answer);
    }
    /** There's nothing to carry on from in the chat `chatId` now, as after a new conversation: the offer goes. */
    settled(chatId: string): void {
        this.#said.delete(chatId);
    }
    /** The chat `chatId` shares again: nothing from while it was separate is carried on from, or kept for every chat to see. */
    #startedAfresh(chatId: string): void {
        this.settled(chatId);
        for (const answer of [...this.#unfinished.keys()])
            if (this.chatOf(answer) === chatId)
                this.#unfinished.delete(answer);
    }
    #mayGoOn(answer: string): boolean {
        return this.#unfinished.has(answer) && answer === this.#said.get(this.chatOf(answer))?.findLast(id => this.#isTheirs(id));
    }
    /** Whether the owner said `id` in their chat, or a run answered them with it. A run's record may come after its words: until then only one that stopped at a limit is known to be theirs, as the broker says that of no schedule's. */
    #isTheirs(id: string): boolean {
        const run = this.#runs.get(id);
        return run === undefined || (this.#isAnswer.get(run) ?? this.#unfinished.has(id));
    }
    /** The run an offer to keep is for, by the offer's id; none for any other message. */
    keepable(id: string): string | undefined {
        return id.endsWith(KEEP_SUFFIX) ? this.#toKeep(id.slice(0, -KEEP_SUFFIX.length)) : undefined;
    }
    /** The run whose ask may be kept for later, under `answer`: none in a separate chat, as every chat may be given what's on the Ideas page (WO-082). */
    #toKeep(answer: string): string | undefined {
        return this.#sides.sharing(this.chatOf(answer)) === 'separate' ? undefined : this.#unfinished.get(answer);
    }
    /** The memory an offer to forget is for, by the offer's id; none for any other message. */
    forgettable(id: string): string | undefined {
        return id.endsWith(FORGET_SUFFIX) ? this.#remembered.get(id.slice(0, -FORGET_SUFFIX.length)) : undefined;
    }
    /** The older wish an offer to bring one back is for, by the offer's id; none for any other message. */
    bringable(id: string): string | undefined {
        return id.endsWith(BACK_SUFFIX) ? this.#older.get(id.slice(0, -BACK_SUFFIX.length)) : undefined;
    }
    /** The owner brought `memory` back from the chat: its offer shows the choice made. */
    broughtBack(memory: string): void {
        this.#broughtBack.add(memory);
    }
    /** The owner forgot `memory` from the chat: its offer shows the choice made. */
    forgotten(memory: string): void {
        this.#forgotten.add(memory);
    }
    /** The owner kept what they asked in `run`: its offer shows the choice made. */
    kept(run: string): void {
        this.#kept.add(run);
    }
    /** A run's record, a chat's or scheduled work's: the line under the answer it wrote, opening the record. */
    trail(event: ActivityEvent): void {
        if (event.event !== 'run_summary')
            return;
        const named = (chats: readonly string[] = []): string[] => chats.map(appChat);
        const [from, answeredIn] = [named(event.looked_in), named(event.answered_in)];
        this.#trails.set(event.cell_id, { threadId: event.event_id, line: called => trailLine(event.tools, event.thinking_off ?? 0, event.did, event.said, from.map(called), event.answers, answeredIn.map(called)) });
        this.#isAnswer.set(event.cell_id, event.chat);
    }
    /** A file sent in a chat: an attachment message naming the artifact. Its words are plain text. */
    attach(entry: Attachment, at: string): void {
        this.#updated.set(appChat(entry.chat_id), at);
        this.#messages.set(entry.message_id, { id: entry.message_id, chatId: appChat(entry.chat_id), time: clockTime(at), source: null, reaction: null, kind: 'attachment', role: entry.author === 'user' ? 'user' : 'agent', text: entry.text, artifactId: entry.artifact_id });
    }
    /**
     * A file the owner gave the agent, as the broker put it (WO-041): a notice
     * in the app's words, by the inbox's name for it, which is plain ASCII.
     * The owner's own name for it is never in the text: the chat shows it
     * beside the notice, inert. One holding a secret Hatchling keeps, or that
     * couldn't be checked, is followed by a warning, unless it waited for the
     * owner's yes: they were told before it went in.
     */
    fileIn(entry: FileIn, at: string): void {
        const chatId = appChat(entry.chat_id);
        const time = clockTime(at);
        this.#updated.set(chatId, at);
        const where = isInboxName(entry.placed_as) ? ` It was put in its inbox as ${entry.placed_as}, ${sizeWords(entry.bytes)}.` : '';
        this.#messages.set(entry.message_id, { id: entry.message_id, chatId, time, source: null, reaction: null, kind: 'notice', role: 'agent', text: `You gave Hatchling a file.${where}`, evidenceId: null });
        if (entry.holds_secret && !this.#waited.has(entry.message_id))
            this.#messages.set(`${entry.message_id}${SECRET_SUFFIX}`, { id: `${entry.message_id}${SECRET_SUFFIX}`, chatId, time, source: null, reaction: null, kind: 'error', role: 'agent', text: HOLDS_SECRET, evidenceId: null });
    }
    /**
     * A file the owner gave that waits for their yes, or no longer does and
     * isn't in (#1525): a notice in the place the file's own takes once it is.
     */
    fileHeld(entry: FileHeld, at: string): void {
        const chatId = appChat(entry.chat_id);
        this.#updated.set(chatId, at);
        this.#waited.add(entry.message_id);
        this.#messages.set(entry.message_id, { id: entry.message_id, chatId, time: clockTime(at), source: null, reaction: null, kind: 'notice', role: 'agent', text: HELD_WORDS[entry.state], evidenceId: null });
    }
    /**
     * The broker's word that the agent gave the owner a file (WO-041): a
     * notice of the app's own, by the broker's plain name for it, which
     * is shown only when it is one.
     */
    fileOffered(entry: FileOffered, at: string): void {
        const chatId = appChat(entry.chat_id);
        this.#updated.set(chatId, at);
        const named = isLibraryName(entry.file.name) ? `: ${entry.file.name}, ${sizeWords(entry.file.bytes)}` : `, ${sizeWords(entry.file.bytes)}`;
        this.#messages.set(entry.message_id, { id: entry.message_id, chatId, time: clockTime(at), source: null, reaction: null, kind: 'notice', role: 'agent', text: `Hatchling gave you a file${named}. It is kept in Hatchling’s Library.`, evidenceId: null });
    }
    /** The broker's word that the agent gave the owner a folder. */
    folderOffered(entry: FolderOffered, at: string): void {
        const chatId = appChat(entry.chat_id);
        this.#updated.set(chatId, at);
        const files = entry.folder.files === 1 ? '1 file' : `${entry.folder.files} files`;
        const named = isLibraryName(entry.folder.name) ? `: ${entry.folder.name}, ${files}, ${sizeWords(entry.folder.bytes)}` : `, ${files}, ${sizeWords(entry.folder.bytes)}`;
        this.#messages.set(entry.message_id, { id: entry.message_id, chatId, time: clockTime(at), source: null, reaction: null, kind: 'notice', role: 'agent', text: `Hatchling gave you a folder${named}. It is kept in Hatchling’s Library.`, evidenceId: null });
    }
    /** The broker's word that a file the agent tried to give the owner was withheld. */
    fileWithheld(entry: FileWithheld, at: string): void {
        const chatId = appChat(entry.chat_id);
        this.#updated.set(chatId, at);
        const name = entry.name ?? null;
        const named = name !== null && isLibraryName(name) ? `, ${name},` : '';
        this.#messages.set(entry.message_id, { id: entry.message_id, chatId, time: clockTime(at), source: null, reaction: null, kind: 'error', role: 'agent', text: `Hatchling tried to give you a file${named} and it was withheld: ${WITHHELD}`, evidenceId: null });
    }
    /** Whether a chat exists, so an action never targets one that does not. */
    has(chatId: string): boolean {
        return chatId === MAIN_CHAT || this.#sides.has(chatId);
    }
    /** Whether a message may be sent in the chat: the broker says, where the app doesn't know yet. */
    mayHave(chatId: string): boolean {
        return chatId === MAIN_CHAT || this.#sides.mayHave(chatId);
    }
    /** The chats something was said in, shown or not. */
    known(): readonly string[] {
        return [...this.#updated.keys()];
    }
    /** Fresh chat records: the main one, then the side chats. With no others, the main one is never marked unread: it's the one there is. */
    chats(): Chat[] {
        const sides = this.#sides.chats();
        const at = this.#updated.get(MAIN_CHAT);
        const plain = { channelId: null, pinned: false, archived: false };
        return [
            { id: MAIN_CHAT, title: 'Main', ...plain, unread: sides.length > 0 && this.#unread.has(MAIN_CHAT), ...(at === undefined ? {} : { updatedAt: at }) },
            ...sides.map(({ chat_id: id, title, opened_at }) => ({ id, title, ...plain, unread: this.#unread.has(id), updatedAt: this.#updated.get(id) ?? new Date(opened_at * 1000).toISOString() })),
        ];
    }
    /**
     * Fresh message records, in the order each was first seen; an answer whose
     * run's record has come is followed by the line saying what the run used,
     * and one whose run ran out of steps by the offer to carry on, while it's
     * the last, and the offer to keep what was asked.
     */
    messages(isBehind: (memory: string) => boolean): Message[] {
        return [...this.#messages.values()].filter(entry => this.has(entry.chatId)).flatMap(entry => {
            const run = this.#runs.get(entry.id);
            const trail = run === undefined ? undefined : this.#trails.get(run);
            const shown: Message[] = [{ ...entry }];
            if (trail !== undefined)
                shown.push({ id: `${entry.id}:trail`, chatId: entry.chatId, time: entry.time, source: null, reaction: null, kind: 'notice', role: 'agent', text: trail.line(chatId => this.#sides.called(chatId)), evidenceId: trail.threadId });
            const going = this.#going.has(entry.id);
            const mayGoOn = going || this.#mayGoOn(entry.id);
            if (mayGoOn)
                shown.push({ id: `${entry.id}${GOING_SUFFIX}`, chatId: entry.chatId, time: entry.time, source: null, reaction: null, kind: 'choice', role: 'agent', text: GOING_ASK, options: [GOING], selected: going ? GOING : null });
            const unfinished = this.#toKeep(entry.id);
            if (unfinished !== undefined)
                shown.push({ id: `${entry.id}${KEEP_SUFFIX}`, chatId: entry.chatId, time: entry.time, source: null, reaction: null, kind: 'choice', role: 'agent', text: mayGoOn ? OR_KEEP_ASK : KEEP_ASK, options: [KEEP], selected: this.#kept.has(unfinished) ? KEEP : null });
            const remembered = this.#remembered.get(entry.id);
            if (remembered !== undefined)
                shown.push({ id: `${entry.id}${FORGET_SUFFIX}`, chatId: entry.chatId, time: entry.time, source: null, reaction: null, kind: 'choice', role: 'agent', text: FORGET_ASK, options: [FORGET], selected: this.#forgotten.has(remembered) ? FORGET : null });
            // Offered only while it can be brought back, as the broker's list has it.
            const older = this.#older.get(entry.id);
            const back = older !== undefined && this.#broughtBack.has(older);
            if (older !== undefined && (back || isBehind(older)))
                shown.push({ id: `${entry.id}${BACK_SUFFIX}`, chatId: entry.chatId, time: entry.time, source: null, reaction: null, kind: 'choice', role: 'agent', text: BACK_ASK, options: [BACK], selected: back ? BACK : null });
            return shown;
        });
    }
}
