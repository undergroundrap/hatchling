import { h } from './dom.js';
/**
 * While the agent works: six dots on an orbit tilted away from the owner,
 * turning, so the nearer ones are larger, each brightening in turn, around a
 * core that glows. Hatchling's own warm colour. Still for anyone who asks for
 * less motion.
 */
export function workingMark(): HTMLElement {
    const orbit = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    for (const [key, value] of Object.entries({ viewBox: '0 0 20 20', width: '20', height: '20', class: 'working-orbit', 'aria-hidden': 'true', focusable: 'false' }))
        orbit.setAttribute(key, value);
    for (let dot = 0; dot < 6; dot++) {
        const angle = (dot * Math.PI) / 3;
        const circle = document.createElementNS(orbit.namespaceURI, 'circle');
        for (const [key, value] of Object.entries({ cx: (10 + 7 * Math.sin(angle)).toFixed(2), cy: (10 - 7 * Math.cos(angle)).toFixed(2), r: '2', fill: 'currentColor' }))
            circle.setAttribute(key, value);
        orbit.append(circle);
    }
    return h('span', { class: 'working-mark' }, orbit, h('span', { class: 'working-core' }));
}
