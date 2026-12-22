// The SOUL and MEMORY covers' moving art (#1377): large soft shapes that
// drift slowly all the time, and one sweep of light once the file changed.
// Its colours and shapes are in workspace.css; only `transform` and `opacity`
// are ever animated. It's still while nobody sees it (the panel closed, the
// cover scrolled away, the window out of sight), and for those who ask for
// less motion.
import type { AppContext } from '../../app/context.js';
import { h } from '../../components/dom.js';
export type CoverKind = 'soul' | 'memory';
/** One shape's drift: there and back between two places, forever. */
export interface CoverDrift {
    /** The shape, as workspace.css names it. */
    readonly shape: string;
    readonly duration: number;
    readonly from: string;
    readonly to: string;
}
/** How each cover's shapes drift, the lowest first. In the art's own 190 by 170 pixels. */
export const COVER_DRIFTS: Readonly<Record<CoverKind, readonly CoverDrift[]>> = {
    soul: [
        { shape: 'cover-fold', duration: 24000, from: 'translate(-10px, 14px) rotate(-10deg) scale(1)', to: 'translate(34px, -38px) rotate(32deg) scale(1.12)' },
        { shape: 'cover-glow', duration: 31000, from: 'translate(12px, 10px) rotate(8deg) scale(1)', to: 'translate(-44px, -30px) rotate(-30deg) scale(1.15)' },
    ],
    memory: [
        { shape: 'cover-pool', duration: 29000, from: 'translate(34px, -26px) rotate(14deg) scale(1)', to: 'translate(-16px, 20px) rotate(-42deg) scale(.86)' },
    ],
};
/** The light that crosses a cover once, from beyond one side to beyond the other. */
const SWEEP: Keyframe[] = [{ transform: 'translateX(-130px) rotate(18deg)', opacity: 1 }, { transform: 'translateX(250px) rotate(18deg)', opacity: 1 }];
/** One cover's art: the same element in every redraw of the panel, so a redraw never restarts or jumps it. */
class CoverArt {
    readonly element: HTMLElement;
    readonly #light = h('span', { class: 'cover-light' });
    readonly #drifts: readonly Animation[];
    readonly #reduced = matchMedia('(prefers-reduced-motion: reduce)');
    #sweep: Animation | null = null;
    #seen = false;
    /** The file as last drawn: null until it's been read. */
    #version: string | null = null;
    constructor(kind: CoverKind) {
        const shapes = COVER_DRIFTS[kind].map(drift => ({ drift, node: h('span', { class: `cover-shape ${drift.shape}` }) }));
        this.element = h('span', { class: 'cover-art', 'aria-hidden': 'true' }, ...shapes.map(({ node }) => node), this.#light);
        this.#drifts = shapes.map(({ drift, node }) => node.animate([{ transform: drift.from }, { transform: drift.to }], { duration: drift.duration, easing: 'ease-in-out', direction: 'alternate', iterations: Infinity }));
        // Told too when the cover leaves the page: a closed panel has none.
        new IntersectionObserver(entries => {
            this.#seen = entries.at(-1)?.isIntersecting === true;
            this.#move();
        }).observe(this.element);
        document.addEventListener('visibilitychange', this.#move);
        this.#reduced.addEventListener('change', this.#move);
        this.#move();
    }
    /** The file is now `version`: once, light crosses the cover if it was another. Null says nothing of it. */
    now(version: string | null): void {
        if (version === null || version === this.#version)
            return;
        const changed = this.#version !== null;
        this.#version = version;
        if (!changed || this.#reduced.matches)
            return;
        this.#sweep?.cancel();
        this.#sweep = this.#light.animate(SWEEP, { duration: 1600, easing: 'ease-in-out' });
        this.#move();
    }
    /** Moves what's seen, and holds the rest where it is: a sweep not seen yet waits. */
    readonly #move = (): void => {
        if (this.#reduced.matches)
            this.#sweep?.cancel();
        const moving = this.#seen && !document.hidden && !this.#reduced.matches;
        // Played again once it's over, or cancelled, a sweep would start anew.
        const sweeps = this.#sweep?.playState === 'running' || this.#sweep?.playState === 'paused' ? [this.#sweep] : [];
        for (const animation of [...this.#drifts, ...sweeps]) {
            if (moving)
                animation.play();
            else
                animation.pause();
        }
    };
}
const arts = new WeakMap<AppContext, Map<CoverKind, CoverArt>>();
/** The art of `kind`'s cover, to put in it as it's drawn anew, the file being `version` now (null: not read). */
export function coverArt(ctx: AppContext, kind: CoverKind, version: string | null): HTMLElement {
    const held = arts.get(ctx) ?? new Map<CoverKind, CoverArt>();
    arts.set(ctx, held);
    const art = held.get(kind) ?? new CoverArt(kind);
    held.set(kind, art);
    art.now(version);
    return art.element;
}
