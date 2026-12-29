// The ring round the agent's picture on a call (#1376): each thing a call can
// be doing has a ring of its own, and behind it a halo follows the sound that's
// really there. What's measured goes no further than the halo's size, and it's
// measured only while the halo is seen to move.
import type { AppContext } from '../../app/context.js';
import type { CallPort, CallView } from '../../session/call.js';
import { h } from '../../components/dom.js';
import { icon } from '../../components/icons.js';
/** What the ring shows. Each is another shape in call.css, so colour never says it alone. */
export type RingState = 'asking' | 'starting' | 'listening' | 'working' | 'speaking' | 'muted';
type OnCall = Extract<CallView, {
    kind: 'on';
}>;
/** The ring for `view`. Muted while it works or speaks, it shows that, and the mark on the picture says it's muted. */
export function ringOf(view: OnCall): RingState {
    switch (view.phase) {
        case 'microphone':
            return 'asking';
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
/** Where there's a sound for the halo to follow. */
const HEARD: ReadonlySet<RingState> = new Set(['starting', 'listening', 'speaking']);
/** How soon the halo is as large as the sound is loud, and how soon it's gone again. */
const RISE_MS = 40;
const FALL_MS = 180;
/** How far the halo reaches past the ring. The card's own edge is further. */
const REACH = 0.2;
/** How often the arc of a call that gets ready is drawn anew, and how much of the ring it fills at most before it's ready, of 120 parts. */
const STEP_MS = 250;
const NEARLY = 114;
/** How much of the ring is filled `passed` into getting ready, where that `usual`ly takes so long. */
export function filled(passed: number, usual: number): number {
    return Math.round(Math.max(0, Math.min(1, passed / usual)) * NEARLY * 10) / 10;
}
const SVG = 'http://www.w3.org/2000/svg';
/** The dots of the comet that goes round while the agent works, and how far apart they are, in degrees. */
const DOTS = 14;
const APART = 14;
/** A comet at the top of the ring, its tail behind it as the ring turns: each dot is smaller and fainter than the one before. */
function comet(): SVGGElement {
    const tail = document.createElementNS(SVG, 'g');
    tail.setAttribute('class', 'call-ring-comet');
    for (let dot = 0; dot < DOTS; dot++) {
        const [angle, left] = [-dot * APART * Math.PI / 180, 1 - dot / DOTS];
        const circle = document.createElementNS(SVG, 'circle');
        for (const [name, value] of Object.entries({ cx: (60 + 56.5 * Math.sin(angle)).toFixed(2), cy: (60 - 56.5 * Math.cos(angle)).toFixed(2), r: (1.2 + 4.3 * left).toFixed(2), opacity: (left * left).toFixed(3) }))
            circle.setAttribute(name, value);
        tail.append(circle);
    }
    return tail;
}
/** Three circles, the first two one inside the other, the last filled as the call gets ready, and the comet: call.css draws them as each state has them. */
function circles(): SVGSVGElement {
    const svg = document.createElementNS(SVG, 'svg');
    for (const [name, value] of Object.entries({ viewBox: '0 0 120 120', class: 'call-ring-line', 'aria-hidden': 'true', focusable: 'false' }))
        svg.setAttribute(name, value);
    svg.append(comet());
    for (const [part, r] of [['outer', '56.5'], ['inner', '50.5'], ['done', '56.5']] as const) {
        const circle = document.createElementNS(SVG, 'circle');
        for (const [name, value] of Object.entries({ class: `call-ring-${part}`, cx: '60', cy: '60', r, pathLength: '120' }))
            circle.setAttribute(name, value);
        svg.append(circle);
    }
    return svg;
}
/** What the call waits for the owner with: what they say isn't let through while `isHeld`, and while `isAsking` the agent's work goes on once they've answered. */
export interface Waits {
    readonly isHeld: boolean;
    readonly isAsking: boolean;
}
/** What moves of one call's ring: the same elements in every redraw, so a redraw never restarts it. */
class CallRing {
    readonly #halo = h('span', { class: 'call-halo', 'aria-hidden': 'true' });
    readonly #line = circles();
    readonly #done = this.#line.lastElementChild;
    /** While the call gets ready: since when, and how long that usually takes. */
    #ready: OnCall['ready'];
    #filling: ReturnType<typeof setInterval> | undefined;
    readonly #turn: Animation;
    readonly #reduced = matchMedia('(prefers-reduced-motion: reduce)');
    readonly #port: CallPort;
    #state: RingState = 'asking';
    /** Whether silence goes to Hatchling instead of what the microphone hears. */
    #isUnheard = false;
    /** Whether the agent waits for the owner's answer, and so for now doesn't work. */
    #isAsking = false;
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
    draw(view: OnCall, picture: HTMLElement, { isHeld, isAsking }: Waits): HTMLElement {
        this.#state = ringOf(view);
        this.#isUnheard = (view.muted || isHeld) && this.#state !== 'speaking';
        this.#isAsking = isAsking;
        this.#ready = this.#state === 'starting' ? view.ready : undefined;
        this.#fill();
        this.#move();
        const ring = h('div', { class: 'call-ring', 'data-state': this.#state }, this.#halo, this.#line, picture);
        if (this.#isTimed())
            ring.setAttribute('data-timed', '');
        if (this.#state === 'working' && isAsking)
            ring.setAttribute('data-asks', '');
        if (view.muted)
            ring.append(h('span', { class: 'call-muted-mark', 'aria-hidden': 'true' }, icon('mic', 16)));
        return ring;
    }
    end(): void {
        document.removeEventListener('visibilitychange', this.#move);
        this.#reduced.removeEventListener('change', this.#move);
        this.#turn.cancel();
        clearInterval(this.#filling);
        this.#rest();
    }
    /** Whether it's known how long getting ready takes. */
    #isTimed(): boolean {
        return typeof this.#ready?.usual === 'number';
    }
    /** Fills the ring by how long getting ready took the last time, for as long as it does, also with less motion: it's told, not decoration. */
    #fill(): void {
        const [ready, usual] = [this.#ready, this.#ready?.usual ?? null];
        clearInterval(this.#filling);
        if (ready === undefined || usual === null)
            return;
        const draw = (): void => this.#done?.setAttribute('stroke-dasharray', `${filled(performance.now() - ready.since, usual)} 120`);
        draw();
        this.#filling = setInterval(draw, STEP_MS);
    }
    /** Moves what's happening, where it's seen and wanted, and nothing else. */
    readonly #move = (): void => {
        const isMoving = !document.hidden && !this.#reduced.matches;
        if (!isMoving || !((this.#state === 'working' && !this.#isAsking) || (this.#state === 'starting' && !this.#isTimed())))
            this.#turn.cancel();
        else if (this.#turn.playState !== 'running')
            this.#turn.play();
        if (!isMoving || !HEARD.has(this.#state) || this.#isUnheard)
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
        this.#halo.style.opacity = Math.min(0.6, level * 2).toFixed(3);
        // The line itself grows with it too, so it's plain at a glance that the owner is heard.
        this.#line.style.setProperty('--heard', level.toFixed(3));
    }
}
const rings = new WeakMap<AppContext, CallRing>();
/** `picture` in the ring of the call that's on, which doesn't look as if the owner were heard, or the agent at work, while it `waits`. */
export function callRing(ctx: AppContext, port: CallPort, view: OnCall, picture: HTMLElement, waits: Waits): HTMLElement {
    const ring = rings.get(ctx) ?? new CallRing(port);
    rings.set(ctx, ring);
    return ring.draw(view, picture, waits);
}
/** The call is over: nothing is measured or moves any more. */
export function endRing(ctx: AppContext): void {
    rings.get(ctx)?.end();
    rings.delete(ctx);
}
