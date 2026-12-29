// What keeps and clears your data, for Settings to show. These are commands
// on the machine, not buttons, on purpose: they're root's alone, so no agent
// and no stolen app address can reach them.
import type { ModelState } from './model.js';
export interface DataCommand {
    readonly title: string;
    readonly note: string;
    readonly command: string;
}
/** `item` as it's typed on a Windows install, in PowerShell: its account has no `sudo`. */
export function onWindows(item: DataCommand): DataCommand {
    return { ...item, command: item.command.replace('sudo hatchling-broker', 'wsl -d hatchling-wsl -u root -- hatchling-broker') };
}
/** Where the model runs. Both can be set up, and switched between in the app. */
export const MODEL_COMMANDS: readonly DataCommand[] = [
    {
        title: 'A hosted model',
        note: 'Fast to start, with no model on this machine. It asks for your key at its own prompt. Your words go to the host.',
        command: 'sudo hatchling-broker use-hosted openrouter',
    },
    {
        title: 'A model on this machine',
        note: 'Private, and works offline. Needs a model running here, such as one from Ollama.',
        command: 'sudo hatchling-broker use-local --model <name>',
    },
];
/** More models, each set up beside the one in use, which stays as it is. */
export const MORE_MODEL_COMMANDS: readonly DataCommand[] = [
    {
        title: 'OpenRouter',
        note: 'Hosted. One key reaches many models, some of them free. Your words go to OpenRouter and the model’s host.',
        command: 'sudo hatchling-broker use-hosted openrouter --add',
    },
    {
        title: 'OpenAI’s own API',
        note: 'Hosted, and paid: a spend limit of $100 a month is set if you have none. Your words go to OpenAI.',
        command: 'sudo hatchling-broker use-hosted openai --add',
    },
    {
        title: 'Anthropic’s own API',
        note: 'Hosted, and paid: a spend limit of $100 a month is set if you have none. Your words go to Anthropic.',
        command: 'sudo hatchling-broker use-hosted anthropic --add',
    },
    {
        title: 'Another model on this machine',
        note: 'Private, and works offline. Needs a model running here, such as one from Ollama.',
        command: 'sudo hatchling-broker use-local --model <name> --add',
    },
];
/** Whether it's known that no model is set up. */
export function isWithoutModel(state: ModelState | undefined): boolean {
    return state?.kind === 'read' && (state.model.endpoint === null || (state.model.chosen ?? state.model.configured) === null);
}
/** The models to set up, as Settings lists them: the first, or with one in use, more to switch between. */
export function modelCommands(state: ModelState | undefined): {
    readonly title: string;
    readonly commands: readonly DataCommand[];
} {
    return isWithoutModel(state) ? { title: 'Where your model runs', commands: MODEL_COMMANDS } : { title: 'More models to switch between', commands: MORE_MODEL_COMMANDS };
}
/** Protecting the vault: guided, whatever's plugged in. */
export const PROTECT_COMMAND: DataCommand = {
    title: 'Protect it with a security key',
    note: 'Guided, and safe to run again. Without a key, the vault\u2019s key sits in a file here, and it opens by itself after a restart.',
    command: 'sudo hatchling-broker vault-keyring setup',
};
/** Protecting the vault with no security key: weaker, and said so. */
export const AUTHENTICATOR_COMMAND: DataCommand = {
    title: 'Or protect it with an authenticator app',
    note: 'Guided. Hatchling then waits for a code from your app after each restart. Weaker than a security key: a stolen disk still opens the vault.',
    command: 'sudo hatchling-broker vault-keyring enroll-totp',
};
/** Who can open the vault. */
export const KEY_COMMANDS: readonly DataCommand[] = [
    PROTECT_COMMAND,
    AUTHENTICATOR_COMMAND,
    {
        title: 'Lost a key, or had one stolen',
        note: 'Removes it, and offers a replacement.',
        command: 'sudo hatchling-broker vault-keyring lost-key',
    },
    {
        title: 'Lock it now',
        note: 'Takes the vault\u2019s key out of memory until you unlock it. It needs a security key or an authenticator app.',
        command: 'sudo hatchling-broker lock',
    },
    {
        title: 'Check everything',
        note: 'Says what stops Hatchling working here, and the fix.',
        command: 'sudo hatchling-broker doctor',
    },
];
/** Copying your data out. */
export const BACKUP_COMMAND: DataCommand = {
    title: 'Back up',
    note: 'One sealed file, which opens with what opens your vault.',
    command: 'sudo hatchling-broker backup',
};
/** Copying your data out, and bringing it back. */
export const KEEP_COMMANDS: readonly DataCommand[] = [
    BACKUP_COMMAND,
    {
        title: 'Restore',
        note: 'Puts a backup back, in place of what’s here now. That can’t be undone, so back up first if you may want it again. Your usage limits, the sites you’ve blocked and a pause that’s on stay as they are today.',
        command: 'sudo hatchling-broker restore <file>',
    },
];
/** Starting over: each takes a backup first, and asks before it clears. */
export const RESET_COMMANDS: readonly DataCommand[] = [
    {
        title: 'New conversation',
        note: 'Clears the main chat and every side chat, what you wrote in earlier conversations, and the records of what the model was sent. Everything else stays, the files in your agent’s computer too.',
        command: 'sudo hatchling-broker reset conversation',
    },
    {
        title: 'Reset the agent',
        note: 'Clears the main chat and every side chat, what you wrote in earlier conversations, its memory, goals, schedules and work, the list of addresses it opened, the Library, and everything in its computer: the files you gave it too. The skills you turned on are off again. Your API keys, sign-ins and security keys stay, and so do your usage limits and what’s been counted toward them.',
        command: 'sudo hatchling-broker reset agent',
    },
    {
        title: 'Erase everything',
        note: 'Clears all of that, and erases your API keys, your sign-ins, the sites you allowed or blocked, the output gate’s log and your overrides of it, your usage limits with what’s been counted toward them, and what opens your vault. Your settings stay, and your security keys aren’t changed, but you set them up again.',
        command: 'sudo hatchling-broker reset everything',
    },
];
