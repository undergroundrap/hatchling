// The Machine view's entry: started from the address `hatchling-host` printed,
// with the operator token in its fragment. Without one, it says where to get it.
import { operatorFromPlace } from './adapters/operator/launch.js';
import type { Machine } from './adapters/operator/client.js';
import { unlessPressed, watchPresses } from './components/press.js';
import { render, withoutToken } from './machine/view.js';
const root = document.getElementById('app');
if (!root)
    throw new Error('The Machine view\'s mounting element is missing.');
let shown: Machine | undefined;
/** Shows it as it is now. A control isn't drawn anew while it's held down: it would never be clicked. */
const show = (): void => {
    if (shown)
        render(root, shown);
};
const client = operatorFromPlace(location, address => { history.replaceState(null, '', address); }, machine => {
    shown = machine;
    unlessPressed(show);
});
if (client === undefined)
    root.replaceChildren(withoutToken());
else {
    watchPresses(window);
    render(root, client.machine);
    window.addEventListener('pagehide', () => { client.stop(); }, { once: true });
}
