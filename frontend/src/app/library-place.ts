// Where in the Library the app is taken to: by a link, the address, back or
// forward. The files the owner gave the agent are a page of it (#526).
import type { InboxPort } from '../session/inbox.js';
import type { LibraryFilter, UiState } from './context.js';
function isLibraryFilter(value: string): value is LibraryFilter { return ['all', 'documents', 'web', 'images', 'videos', 'audio', 'system', 'trash', 'inbox'].includes(value); }
/**
 * Sets the Library's page to the one `detail` names, all of it for a name
 * that's none. What the owner gave the agent opens whole, whatever was
 * searched for elsewhere, and is read again: nothing tells of a file the
 * agent's computer lost, and what couldn't be read then may be now.
 */
export function openLibrary(ui: Pick<UiState, 'libraryFilter' | 'navSearch'>, inbox: InboxPort | undefined, detail: string): void {
    ui.libraryFilter = detail.startsWith('system') ? 'system' : isLibraryFilter(detail) ? detail : 'all';
    if (ui.libraryFilter !== 'inbox')
        return;
    ui.navSearch = '';
    void inbox?.opened();
}
