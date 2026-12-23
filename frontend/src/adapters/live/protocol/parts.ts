// An answer too long for one frame comes in parts: `action_part` frames, then
// the `action_result` that ends every answer. Each part is the whole answer but
// for its lists, which go on in the next one where they ended: a list of the
// result, or of a value directly in it. The broker's own copy of this is
// `hatchling_core::ui::parts`.
import { isUiActionResult } from './decode.js';
import type { UiActionResult } from './generated.js';
type Fields = Record<string, unknown>;
function isFields(value: unknown): value is Fields {
    return typeof value === 'object' && value !== null && !Array.isArray(value);
}
/**
 * `whole` with the part `next` added; `inner` says whether the lists of the
 * values in it go on too. No name in an answer is ever written into an object:
 * `__proto__` is one too, and would change every object there is.
 */
function goneOn(whole: object, next: object, inner: boolean): Fields {
    const fields = new Map<string, unknown>(Object.entries(whole));
    for (const [key, value] of Object.entries(next)) {
        const kept = fields.get(key);
        if (Array.isArray(kept) && Array.isArray(value))
            fields.set(key, kept.concat(value));
        else
            fields.set(key, inner && isFields(kept) && isFields(value) ? goneOn(kept, value, false) : value);
    }
    return Object.fromEntries(fields);
}
/**
 * The whole answer that came as `parts` and ended in `last`: `last` alone when
 * there were none, or when it says something else than they did, as a refusal
 * does. `undefined` when what they make together is no answer.
 */
export function wholeAnswer(parts: readonly UiActionResult[], last: UiActionResult): UiActionResult | undefined {
    if (parts.length === 0 || parts.some(part => part.result !== last.result))
        return last;
    const whole = [...parts, last].reduce<Fields>((before, part) => goneOn(before, part, true), {});
    return isUiActionResult(whole) ? whole : undefined;
}
