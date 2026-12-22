// The SOUL and MEMORY covers' white words, at 4.5:1 or more everywhere on
// the cover, wherever its shapes have drifted to, under the lightest grain
// there can be, and in the light that crosses it (#1377). Worked out from the
// colours in workspace.css, the drifts in cover-art.ts and the grain's own
// bounds, as a browser composes them; tests/e2e/cover_cases.py measures the
// pixels a browser draws.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { COVER_DRIFTS } from '../../dist/app/features/context/cover-art.js';
const css = readFileSync('src/styles/workspace.css', 'utf8').replace(/\/\*[\s\S]*?\*\//g, '');
const grain = readFileSync('public/media/cover-grain.svg', 'utf8');
const [WIDTH, HEIGHT, STEPS, EVERY] = [190, 170, 16, 3];
const rule = selector => {
    const found = css.split('\n').filter(line => line.startsWith(`${selector} {`));
    assert.equal(found.length, 1, `one rule for ${selector}`);
    return Object.fromEntries(found[0].slice(selector.length + 2, found[0].lastIndexOf('}')).split(';').map(part => part.trim()).filter(Boolean).map(part => [part.slice(0, part.indexOf(':')), part.slice(part.indexOf(':') + 1).trim()]));
};
const colour = hex => { const parts = hex.slice(1).match(/../g).map(part => parseInt(part, 16) / 255); return parts.length === 3 ? [...parts, 1] : parts; };
const linear = value => value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
/** White's contrast on `background`. */
const contrast = ([r, g, b]) => 1.05 / (0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b) + 0.05);
/** The stops of a gradient, each with its place: its first and last at the ends when they have none. */
const stops = gradient => {
    const found = [...gradient.matchAll(/(#[0-9a-f]{6}(?:[0-9a-f]{2})?)(?: ([\d.]+)%)?/g)].map(([, hex, at]) => [colour(hex), at === undefined ? null : Number(at) / 100]);
    return found.map(([value, at], index) => [value, at ?? index / (found.length - 1)]);
};
/** A gradient's colour at `at`, mixed premultiplied, as CSS does. */
const along = (list, at) => {
    const next = list.findIndex(([, place]) => at <= place);
    if (next <= 0)
        return list.at(next)[0];
    const [[a, from], [b, to]] = [list[next - 1], list[next]];
    const part = (at - from) / (to - from), alpha = a[3] + (b[3] - a[3]) * part;
    return alpha === 0 ? [0, 0, 0, 0] : [...[0, 1, 2].map(k => (a[k] * a[3] + (b[k] * b[3] - a[k] * a[3]) * part) / alpha), alpha];
};
const over = (below, above) => [0, 1, 2].map(k => below[k] + (above[k] - below[k]) * above[3]);
/** Grey `grey` at `strength`, blended by overlay. */
const grained = (below, grey, strength) => below.slice(0, 3).map(value => value + ((value <= 0.5 ? 2 * value * grey : 1 - 2 * (1 - value) * (1 - grey)) - value) * strength);
const pixels = value => { assert.match(value, /^-?[\d.]+px$/); return parseFloat(value); };
const placed = transform => {
    const found = /^translate\((-?[\d.]+)px, (-?[\d.]+)px\) rotate\((-?[\d.]+)deg\) scale\(([\d.]+)\)$/.exec(transform);
    assert.ok(found, `a drift this test can follow: ${transform}`);
    return found.slice(1).map(Number);
};
/** What a drifting shape paints at a point of the cover, `part` of the way through its drift. */
const shapeOf = drift => {
    const box = rule('.cover-shape'), own = rule(`.${drift.shape}`);
    const [width, height] = [pixels(box.width), pixels(box.height)];
    assert.match(own.background, /^radial-gradient\(ellipse 50% 50% at 50% 50%, /);
    const list = stops(own.background), from = placed(drift.from), to = placed(drift.to);
    return part => {
        const [x, y, turn, scale] = from.map((value, index) => value + (to[index] - value) * part);
        const [cx, cy, angle] = [pixels(own.left) + width / 2 + x, pixels(own.top) + height / 2 + y, turn * Math.PI / 180];
        return (px, py) => {
            const u = ((px - cx) * Math.cos(angle) + (py - cy) * Math.sin(angle)) / scale, v = ((py - cy) * Math.cos(angle) - (px - cx) * Math.sin(angle)) / scale;
            return Math.abs(u) > width / 2 || Math.abs(v) > height / 2 ? [0, 0, 0, 0] : along(list, Math.hypot(2 * u / width, 2 * v / height));
        };
    };
};
const baseOf = background => {
    if (background.startsWith('#'))
        return () => colour(background);
    const degrees = /^linear-gradient\((\d+)deg, /.exec(background);
    assert.ok(degrees, background);
    const angle = Number(degrees[1]) * Math.PI / 180, list = stops(background);
    const length = Math.abs(WIDTH * Math.sin(angle)) + Math.abs(HEIGHT * Math.cos(angle));
    return (x, y) => along(list, ((x - WIDTH / 2) * Math.sin(angle) - (y - HEIGHT / 2) * Math.cos(angle)) / length + 0.5);
};
/** The lightest grey the grain can be, and how strongly it's laid on. */
const grainOf = () => {
    // Worked out as it's written, not in linear light, which would lighten it past its bounds.
    assert.match(grain, /color-interpolation-filters="sRGB"/);
    const tables = [...grain.matchAll(/<feFunc([RGB]) type="table" tableValues="([^"]+)"\/>/g)];
    assert.deepEqual(tables.map(([, channel]) => channel), ['R', 'G', 'B']);
    assert.equal(rule('.identity-cover::after')['mix-blend-mode'], 'overlay');
    return [Math.max(...tables.flatMap(([, , values]) => values.split(' ').map(Number))), Number(rule('.identity-cover::after').opacity)];
};
for (const kind of ['soul', 'memory'])
    test(`${kind}: white words keep 4.5:1 everywhere on the cover, at every moment, grain and light on it`, t => {
        const [lightest, strength] = grainOf();
        const base = baseOf(rule(`.cover-${kind}`).background);
        const shapes = COVER_DRIFTS[kind].map(shapeOf);
        let least = { ratio: Infinity };
        // Each shape has its own pace, so every place of one meets every place of the other.
        for (let moment = 0; moment < (STEPS + 1) ** shapes.length; moment++) {
            const parts = shapes.map((_, index) => Math.floor(moment / (STEPS + 1) ** index) % (STEPS + 1) / STEPS);
            const paints = shapes.map((shape, index) => shape(parts[index]));
            for (let y = 0.5; y < HEIGHT; y += EVERY)
                for (let x = 0.5; x < WIDTH; x += EVERY) {
                    const ratio = contrast(grained(paints.reduce((below, paint) => over(below, paint(x, y)), base(x, y)), lightest, strength));
                    if (ratio < least.ratio)
                        least = { ratio, x, y, parts };
                }
        }
        // The light covers what's under it more or less, so it's at its lightest by itself.
        const light = Math.min(...stops(rule(`.cover-${kind} .cover-light`).background).map(([value]) => contrast(grained(value, lightest, strength))));
        t.diagnostic(`${kind}: least ${least.ratio.toFixed(2)}:1 at ${least.x}, ${least.y}, ${least.parts} of the way through; ${light.toFixed(2)}:1 in the light`);
        assert.ok(least.ratio >= 4.5, `${kind}: ${least.ratio.toFixed(2)}:1 at ${least.x}, ${least.y}`);
        assert.ok(light >= 4.5, `${kind}, in the light: ${light.toFixed(2)}:1`);
    });
test('the covers\' words are plain white, and nothing lightens a cover under them', () => {
    assert.equal(rule('.identity-cover').color, '#ffffff');
    const about = css.split('\n').filter(line => /^[^{]*(?:\.identity-cover\b|\.cover-)/.test(line));
    assert.ok(about.length > 10);
    for (const line of about) {
        assert.doesNotMatch(line, /[{;]\s*(?:filter|backdrop-filter|animation|transition)\s*:/, line);
        if (!/svg/.test(line.split('{')[0]) && !line.startsWith('.identity-cover {'))
            assert.doesNotMatch(line, /[{;]\s*color\s*:/, line);
    }
});
