// The ring round the agent's picture on a call (#1376): each thing a call can
// be doing has a ring of its own, and behind it a halo follows the sound that's
// really there. What's measured goes no further than the halo's size, and it's
// measured only while the halo is seen to move.
import type { AppContext } from '../../app/context.js';
import type { CallPort, CallView } from '../../session/call.js';
import { h } from '../../components/dom.js';
import { icon } from '../../components/icons.js';
/** What the ring shows. Each is another shape in call.css, so colour never says it alone. */
export type RingState = 'starting' | 'listening' | 'working' | 'speaking' | 'muted';
type OnCall = Extract<CallView, {
    kind: 'on';
}>;
/** The ring for `view`. Muted while it works or speaks, it shows that, and the mark on the picture says it's muted. */
export function ringOf(view: OnCall): RingState {
    switch (view.phase) {
        case 'microphone':
        case 'starting':
        case 'getting_ready':
            return 'starting';
        case 'listening':
            return view.muted ? 'muted' : 'listening';
        case 'working':
        case 'speaking':
            return view.phase;
    }
}
/** How soon the halo is as large as the sound is loud, and how soon it's gone again. */
const RISE_MS = 40;
const FALL_MS = 180;
/** How far the halo reaches past the ring. The card's own edge is further. */
const REACH = 0.2;
const SVG = 'http://www.w3.org/2000/svg';
/** Two circles, one inside the other: call.css draws them as each state has them. */
function circles(): SVGSVGElement {
    const svg = document.createElementNS(SVG, 'svg');
    for (const [name, value] of Object.entries({ viewBox: '0 0 120 120', class: 'call-ring-line', 'aria-hidden': 'true', focusable: 'false' }))
        svg.setAttribute(name, value);
    for (const [part, r] of [['outer', '56.5'], ['inner', '50.5']] as const) {
        const circle = document.createElementNS(SVG, 'circle');
        for (const [name, value] of Object.entries({ class: `call-ring-${part}`, cx: '60', cy: '60', r, pathLength: '120' }))
            circle.setAttribute(name, value);
        svg.append(circle);
    }
    return svg;
}
/** What moves of one call's ring: the same elements in every redraw, so a redraw never restarts it. */
class CallRing {
    readonly #halo = h('span', { class: 'call-halo', 'aria-hidden': 'true' });
    readonly #line = circles();
    readonly #turn: Animation;
    readonly #reduced = matchMedia('(prefers-reduced-motion: reduce)');
    readonly #port: CallPort;
    #state: RingState = 'starting';
    /** The frame asked for next, while the halo follows a sound. */
    #frame: number | undefined;
    #last: number | undefined;
    #shown = 0;
    constructor(port: CallPort) {
        this.#port = port;
        this.#turn = this.#line.animate([{ transform: 'rotate(0deg)' }, { transform: 'rotate(360deg)' }], { duration: 2400, iterations: Infinity });
        this.#turn.cancel();
        document.addEventListener('visibilitychange', this.#move);
        this.#reduced.addEventListener('change', this.#move);
    }
    draw(view: OnCall, picture: HTMLElement): HTMLElement {
        this.#state = ringOf(view);
        this.#move();
        const ring = h('div', { class: 'call-ring', 'data-state': this.#state }, this.#halo, this.#line, picture);
        if (view.muted)
            ring.append(h('span', { class: 'call-muted-mark', 'aria-hidden': 'true' }, icon('mic', 16)));
        return ring;
    }
    end(): void {
        document.removeEventListener('visibilitychange', this.#move);
        this.#reduced.removeEventListener('change', this.#move);
        this.#turn.cancel();
        this.#rest();
    }
    /** Moves what's happening, where it's seen and wanted, and nothing else. */
    readonly #move = (): void => {
        const isMoving = !document.hidden && !this.#reduced.matches;
        if (!isMoving || this.#state !== 'working')
            this.#turn.cancel();
        else if (this.#turn.playState !== 'running')
            this.#turn.play();
        if (!isMoving || (this.#state !== 'listening' && this.#state !== 'speaking'))
            this.#rest();
        else
            this.#frame ??= requestAnimationFrame(this.#follow);
    };
    #rest(): void {
        if (this.#frame !== undefined)
            cancelAnimationFrame(this.#frame);
        this.#frame = undefined;
        this.#last = undefined;
        this.#show(0);
    }
    readonly #follow = (now: number): void => {
        this.#frame = undefined;
        // Gone with its page: the next one drawn starts it again.
        if (!this.#halo.isConnected) {
            this.#rest();
            return;
        }
        const level = this.#port.level();
        const passed = now - (this.#last ?? now);
        this.#last = now;
        const next = this.#shown + (level - this.#shown) * (1 - Math.exp(-passed / (level > this.#shown ? RISE_MS : FALL_MS)));
        this.#show(level === 0 && next < 0.005 ? 0 : next);
        this.#frame = requestAnimationFrame(this.#follow);
    };
    #show(level: number): void {
        if (level === this.#shown)
            return;
        this.#shown = level;
        this.#halo.style.transform = `scale(${(1 + REACH * level).toFixed(3)})`;
        this.#halo.style.opacity = Math.min(0.45, level * 2).toFixed(3);
    }
}
const rings = new WeakMap<AppContext, CallRing>();
/** `picture` in the ring of the call that's on. */
export function callRing(ctx: AppContext, port: CallPort, view: OnCall, picture: HTMLElement): HTMLElement {
    const ring = rings.get(ctx) ?? new CallRing(port);
    rings.set(ctx, ring);
    return ring.draw(view, picture);
}
/** The call is over: nothing is measured or moves any more. */
export function endRing(ctx: AppContext): void {
    rings.get(ctx)?.end();
    rings.delete(ctx);
}
