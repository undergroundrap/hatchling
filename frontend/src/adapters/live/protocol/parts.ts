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
/** Adds the part `next` to `whole`; `inner` says whether the lists of the values in it go on too. */
function goOn(whole: Fields, next: object, inner: boolean): void {
    const entries: [
        string,
        unknown
    ][] = Object.entries(next);
    for (const [key, value] of entries) {
        const kept = whole[key];
        if (Array.isArray(kept) && Array.isArray(value))
            whole[key] = kept.concat(value);
        else if (inner && isFields(kept) && isFields(value))
            goOn(kept, value, false);
        else
            whole[key] = isFields(value) ? { ...value } : value;
    }
}
/**
 * The whole answer that came as `parts` and ended in `last`: `last` alone when
 * there were none, or when it says something else than they did, as a refusal
 * does. `undefined` when what they make together is no answer.
 */
export function wholeAnswer(parts: readonly UiActionResult[], last: UiActionResult): UiActionResult | undefined {
    if (parts.length === 0 || parts.some(part => part.result !== last.result))
        return last;
    const whole: Fields = {};
    for (const part of [...parts, last])
        goOn(whole, part, true);
    return isUiActionResult(whole) ? whole : undefined;
}
