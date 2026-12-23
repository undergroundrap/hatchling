// What time it is by Hatchling's clock, told by the times of its events: a
// table of what comes, and what's known after each. An event can be late,
// never early.
import test from 'node:test';
import assert from 'node:assert/strict';
import { HatchlingClock } from '../../dist/app/adapters/live/clock.js';
const START = Date.parse('2026-12-23T12:00:00Z'), MIN = 60;
/**
 * Goes through `steps`, each `[second, what, value, known, clock]`, in seconds
 * from the start by the page's count: `live` and `kept` bring an event `value`
 * seconds ahead of it, `device` sets this device's clock `value` seconds
 * ahead, and `opened` is a new connection. After each, the time that's `known`
 * is so many seconds ahead, or it isn't known, and no earlier than `clock`.
 */
function follow(name, steps) {
    const clock = new HatchlingClock();
    let ahead = 0;
    for (const [second, what, value, known, atLeast] of steps) {
        const page = 5000 + second * 1000;
        const now = () => ({ page, device: START + (second + ahead) * 1000 });
        if (what === 'device')
            ahead = value;
        else if (what === 'opened')
            clock.opened();
        else if (what !== 'nothing')
            clock.heard(START + (second + value) * 1000, what === 'live', now());
        const from = time => time === null ? null : (time - START) / 1000 - second;
        assert.deepEqual([from(clock.time(now())), from(clock.clock(page))], [known, atLeast], `${name}: ${second} s, ${what} ${value ?? ''}`);
    }
}
const NEVER = Number.NEGATIVE_INFINITY;
test('what’s known of Hatchling’s clock after each thing that comes', () => {
    for (const [name, steps] of Object.entries({
        'an event as it happens tells it, and it goes on from there': [
            [0, 'nothing', null, null, NEVER], [1, 'live', 0, 0, 0], [500, 'nothing', null, 0, 0], [501, 'live', -1, -1, -1], [502, 'live', 2, 2, 2],
        ],
        'one that was kept tells only what it’s not before': [
            [0, 'kept', -3 * 60 * MIN, null, -3 * 60 * MIN], [1, 'kept', -2, null, -2], [2, 'live', 0, 0, 0],
        ],
        'a late one alone isn’t believed, and the next in time is, at once': [
            [0, 'live', 0, 0, 0], [60, 'live', -20 * MIN, null, 0], [61, 'live', -1, -1, -1],
        ],
        'ten seconds late is no doubt, and more is': [
            [0, 'live', 0, 0, 0], [1, 'live', -10, -10, -10], [2, 'live', -20.5, null, -10],
        ],
        'the first one: a minute behind this device is no doubt, and more is': [
            [0, 'live', -60, -60, -60],
        ],
        'the first one, too far behind': [
            [0, 'live', -61, null, -61], [9, 'live', -61, null, -61], [10, 'live', -61, -61, -61],
        ],
        'the first after a gap in what was kept is hours old': [
            [0, 'kept', -4 * 60 * MIN, null, -4 * 60 * MIN], [3, 'live', -3 * 60 * MIN, null, -3 * 60 * MIN], [4, 'live', 0, 0, 0],
        ],
        'late ones that come at once say it once, and ones that don’t agree say nothing: the last to differ is the one another has to agree with': [
            [0, 'live', 0, 0, 0], [60, 'live', -20 * MIN, null, 0], [60, 'live', -20 * MIN, null, 0], [69, 'live', -20 * MIN + 9, null, 0], [80, 'live', -10 * MIN, null, 0], [85, 'live', -10 * MIN, null, 0], [89, 'nothing', null, null, 0], [90, 'live', -10 * MIN, -10 * MIN, -10 * MIN],
        ],
        'Hatchling’s clock was set back half an hour, and forward again': [
            [0, 'live', 0, 0, 0], [60, 'live', -30 * MIN, null, 0], [65, 'live', -30 * MIN, null, 0], [70, 'live', -30 * MIN - 3, -30 * MIN - 3, -30 * MIN - 3], [71, 'live', -30 * MIN, -30 * MIN, -30 * MIN], [72, 'live', 0, 0, 0],
        ],
        'this device is five minutes ahead': [
            [0, 'device', 5 * MIN, null, NEVER], [1, 'live', 0, null, 0], [5, 'live', 0, null, 0], [12, 'live', 0, 0, 0], [13, 'live', -20 * MIN, null, 0], [14, 'live', 0, 0, 0],
        ],
        'this device is five minutes behind': [
            [0, 'device', -5 * MIN, null, NEVER], [1, 'live', 0, 0, 0], [30, 'live', -4 * MIN, null, 0], [31, 'live', 0, 0, 0],
        ],
        'the device slept, or its clock was set: it isn’t known until something comes': [
            [0, 'live', 0, 0, 0], [1, 'device', 10, 0, 0], [1, 'device', 11, null, 0], [1, 'device', -11, null, 0], [2, 'device', 3 * 60 * MIN, null, 0], [3, 'live', 60 * MIN, null, 60 * MIN], [4, 'live', 3 * 60 * MIN, 3 * 60 * MIN, 3 * 60 * MIN],
        ],
        'on a new connection nothing’s known until an event comes, however it was before': [
            [0, 'live', 0, 0, 0], [60, 'opened', null, null, 0], [61, 'kept', -40, null, -40], [62, 'live', 0, 0, 0],
            [70, 'live', -20 * MIN, null, 0], [71, 'opened', null, null, 0], [90, 'live', -20 * MIN, null, 0], [91, 'live', 1, 1, 1],
        ],
        'a time that isn’t one is nothing': [[0, 'live', 0, 0, 0], [1, 'live', Number.NaN, 0, 0]],
    }))
        follow(name, steps);
});
