import { installAgentControl } from './automation/bridge.js';
import { askTheHost } from './adapters/live/client.js';
import { liveFromPlace, tabTokens } from './adapters/live/launch.js';
import { createBrowserAdapter } from './adapters/scripted-adapter.js';
import { addressNotice } from './app/address-notice.js';
import { App } from './app/controller.js';
import { browserSound } from './components/call-sound.js';
const root = document.getElementById('app');
const dialogs = document.getElementById('dialog-root');
const toasts = document.getElementById('toast-root');
if (!root || !dialogs || !toasts)
    throw new Error('The application mounting elements are missing.');
// Live when `hatchling-host` served the page with a UI token, or this tab kept
// one from an earlier load; scripted otherwise.
const live = liveFromPlace(location, address => { history.replaceState(null, '', address); }, tabTokens(), browserSound());
const adapter = live ?? createBrowserAdapter();
const app = new App(adapter, root, dialogs, toasts);
const disposeAgentControl = installAgentControl(app);
const end = (): void => { disposeAgentControl(); app.dispose(); };
window.addEventListener('pagehide', end, { once: true });
// A real install opened with no key: say so, rather than show the demo. The
// demo ends first, or it would draw itself over the notice again.
if (live === undefined) {
    void askTheHost().then((state) => {
        if (state === 'no-host')
            return;
        window.removeEventListener('pagehide', end);
        end();
        const notice = addressNotice(state === 'locked');
        root.replaceChildren(notice);
        toasts.replaceChildren();
        document.title = `${notice.querySelector('h1')?.textContent ?? ''} — hatchling`;
        // The keyboard was in what went.
        notice.focus();
    });
}
