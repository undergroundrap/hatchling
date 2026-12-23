import { h, type Child } from './dom.js';
import { inlineText } from './markdown.js';
/** The commands Hatchling's own sentences tell the owner to run, each written there between backticks. */
export const COMMANDS: readonly string[] = ['hatchling-broker doctor', 'sudo hatchling-broker doctor', 'hatchling-host url', 'sudo systemctl start hatchling', 'journalctl -u hatchling'];
/** `text` for a place that holds words alone, such as a tooltip: those commands without their backticks. */
export function plainCommands(text: string): string {
    return COMMANDS.reduce((said, command) => said.replaceAll(`\`${command}\``, command), text);
}
/**
 * `text`, for `h`, with each of those commands set as code. Words that may be
 * the agent's, such as why a result was kept, are shown in the same places as
 * those sentences: only a command of that list is ever set, and all else is
 * the text it is, as `shown` gives it.
 */
export function withCommands(text: string, shown: (run: string) => Child = run => run): Child[] {
    const parts: Child[] = [];
    let rest = text;
    for (;;) {
        const first = COMMANDS.map(command => ({ command, at: rest.indexOf(`\`${command}\``) })).filter(({ at }) => at >= 0).sort((a, b) => a.at - b.at)[0];
        if (first === undefined)
            return [...parts, shown(rest)];
        const { command, at } = first;
        parts.push(shown(rest.slice(0, at)), h('span', { class: 'command-said' }, inlineText(`\`${command}\``)));
        rest = rest.slice(at + command.length + 2);
    }
}
