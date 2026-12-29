# Hatchling UI / UX style guide

**Design contract · 1.12.0 · 25 September 2026**

Read this before changing any screen. This guide describes the existing Hatchling app and its approved iterations; it is not a new visual direction. The current source, actual-app screenshots, and acceptance tests accompany it. Changes to a shared pattern must update its implementation, this guide, and the affected tests together.

## 1. Keep the identity and the interaction model

Hatchling is a quiet, personal workspace. Use neutral surfaces, readable text, restrained borders, generous reading space and a small number of clear actions. Do not turn each page into a dashboard of decorated cards. Ideas and goals use open rows; documents are reading surfaces; cards are appropriate for contained files, previews, approvals and notices.

Use **Hatchling** in prose and **hatchling** in the existing product-name treatment. The only approved default companion is the supplied chick in `public/media/hatchling-mascot.png`. Preserve the full original; avatar derivatives, image samples, video posters and actual sample footage must agree. Respect a user's custom avatar. Provider icons identify services, not the assistant. Do not introduce a new mascot, stock companion, generated mockup, or screenshot as app content.

Preserve these product decisions:

- Side chats and **Connector chats** are separate. Connector chats remain at the bottom with independent collapse, unread and connection states.
- A pending task approval sits **above the composer**, in the layout, not over the input. Request identity and outcomes match Activity and Approvals history.
- That approval takes only the room the chat's notices and its message box leave. Its words scroll; its answers stay at its foot, in sight, and **More to read** stands over them until the words' end is reached. Never cut the words short, and never let the answers scroll away, but in a window so short that under 80px would be left for the words: there the answers follow them, and only **More to read** stays in sight. At the end its room stays, empty, in both: pressing it on to there never ends on an answer. Read to its end, it's still there after a redraw and as its room changes, and left anywhere else it stays there. What the owner opens on it stays where they pressed it, also at the end: `data-keeps-end` asks `replacePreservingFocus` for that, and only this dock does. The count of requests and its arrows are part of the foot, under the answers. The answers stand at the same place whether the card fits or not: the foot always reaches the card's edge, and a scroll bar takes its room from beside the words.
- The request on the screen stays there until it's answered, closed or run out, or the owner goes to another; one that arrives only changes the count. Another revision opens at its top, and an item it adds to a batch isn't ticked, also after a reload or on another device: it says **New on this card. Tick it to keep it.** On a card the page first meets at a later revision, nothing is ticked, as it can't be known what was added: **This card changed before it got to this page. Tick it to keep it.**
- Wherever the owner says yes to something the agent asked, the row of answers goes through `onlyWhenMeant` (`components/settled.ts`), with what they answer, to the revision. A press counts only when it could have pressed that button right there for the half second before, whatever moved it or put it there, or lay over it: a new card, another revision, a resize, a scroll, a growing draft, a zoomed page that's panned, a menu, a dialog, a notice that goes by itself. Nor does it count within 8 px of where a press on something else was in that half second: it's the other half of that one. By the keyboard it counts when the button was there for that long, and behind no dialog. A press that doesn't count does nothing, nothing is said of it, and the buttons aren't drawn off for it. A key held down gives one answer. A dialog that is itself the yes is opened with `isAnswer`. What holds such a row keeps it where it is as it grows or shrinks: a row that grows upwards goes by its foot in `page-motion.ts`, as the waiting card does.
- Drafts, outbox items, file preparation, scroll position and approvals remain attached to the owning chat. A late response does not navigate the user away or overwrite their next draft.
- “Permission allowed” does not mean “action completed.” Missing delivery, payment or approval evidence must never be dressed up as success.
- Do not remount an active editor or the persistent profile for unrelated updates. Keep focus, selection, independent scrolling, and reduced-motion cancellation.

The uploaded mobile views are **future design references**, not approval to replace the current navigation now. Their useful patterns are noted in section 9. Never copy their account data, conversation text, research reports or browser chrome into fixtures.

## 2. Sources of truth and ownership

| Concern | Owner |
| --- | --- |
| Core palette, fonts and shared new primitives | `src/styles/tokens.css` |
| Native control defaults, shell and baseline components | `src/styles/app.css`, `workspace.css` |
| Ideas, goals, feed and library visual patterns | `src/styles/surfaces.css` |
| Comfortable / Compact / Large scale rules | `src/styles/polish.css` |
| Current chat and reading-column proportions | `src/styles/touchup.css` |
| Conversation location and navigation | `src/styles/chat-navigation.css` |
| Delivery, history recovery and connector organization | `src/styles/reliability.css` |
| Approval cards, approval history, reaction alignment | `src/styles/approvals.css` |
| Shared loading / media states | `src/styles/loading.css` |
| Files the agent gave, the look inside one, blocks of code in a live answer, files the owner gives | `src/styles/file-cards.css` |
| A call that's on: its card, the phone's picture, the ring and the round buttons | `src/styles/call.css` |
| Notifications of a live install: its lines and pills, and the count in the rail | `src/styles/notifications.css` |
| All popup action-menu surfaces and rows | `src/styles/menus.css`, `--menu-*` tokens |
| Embedded-preview-safe URL history | `src/app/route-location.ts` |
| Native buttons, menus, dialogs, SVGs | `src/components/ui.ts`, `dialog.ts`, `floating.ts`, `icons.ts` |
| Shared loading markup and state views | `skeleton.ts`, `loading-image.ts`, `content-state.ts` in `src/components/` |
| View-only resource operation / demo state | `src/app/content-loading.ts` |

This app has a historical CSS cascade. **Do not reorder, flatten or globally refactor it as an incidental fix.** Some early root geometry is deliberately overridden by later files, and sidebar resizing adds a view-owned width. Inspect computed styles, not just the first token definition. `index.html` is the stylesheet-order manifest; the standalone builder now reads that same order so the two previews cannot silently omit a new stylesheet.

For a local fix, edit the owning component. For a genuinely new family, add one scoped file and reuse shared tokens. Do not add another last-loaded overrides sheet for every iteration. Do not change protocol locks or the original presentation lock to hide a difference.

## 3. Color and elevation

Use semantic names, not hard-coded hex values in new feature CSS. Theme selection remains Dark, Light or System. Colors below are the current core tokens; they are not permission to recolor the app.

| Token | Dark | Light | Use |
| --- | --- | --- | --- |
| `--bg` | `#181818` | `#ffffff` | Workspace canvas |
| `--surface` | `#202020` | `#f1f2f4` | Subtle contained area |
| `--surface-raised` | `#282828` | `#e9ebee` | Higher surface / muted card |
| `--surface-control` | `#424242` | `#e4e7eb` | Neutral controls |
| `--composer-bg` | `#323232` | `#e4e7eb` | Composer / compact navigation |
| `--text` | `#f3f4f5` | `#22252a` | Primary text |
| `--muted` | `#b4b7bc` | `#5c626d` | Explanations / secondary text |
| `--border` | `#303030` | `#e0e3e7` | Surface boundaries |
| `--border-strong` | `#62666c` | `#828997` | Inputs and emphasized boundaries |
| `--focus` | `#8ecbff` | `#0064b8` | Keyboard focus |
| `--primary` | `#2496f3` | `#0071cd` | Blue system accents / send control |
| `--primary-text` | `#071523` | `#ffffff` | Text on that blue treatment |

Use `--success`, `--attention` and `--danger` only for their semantic states. A status also needs a word or icon; color is not sufficient. Editorial links, tracking and context typography have their existing tokens in `surfaces.css` and `tokens.css`. New status body text should use the higher-contrast `--muted`, not a low-opacity paragraph.

**White is the default selectable accent.** `features/settings/appearance.ts` derives `--bubble-user` / `--bubble-text` and `--theme-color` / `--theme-on-color` together; do not override only a background. `details.css` applies the selected theme pair to primary buttons (white with dark text by default), while existing system accents and the send control use the blue `--primary` pair. Do not change primary buttons to blue just because the base palette contains blue. Avatar-derived color remains opt-in.

Prefer separation through surface and border. Reserve the existing `--shadow` for elevation such as a dialog. Do not add glows, colored gradients or saturated skeletons.

## 4. Typography, spacing and geometry

Reuse `--font-ui` and `--font-mono`. There are no downloadable or bundled fonts. Do not introduce a separate heading font, CSS `zoom`, or a global transform to fit more text.

Body text in the existing shell starts at 15px times `--ui-scale`; chat text starts at 16px times that scale. Page headings generally start at 34px, section headings at 20px, labels at 13–14px and metadata at 11–12px. Preserve each established component's reading density. For **new** primitives use `--text-xs`, `--text-sm`, `--text-body`, `--text-title` (12, 14, 16, 20 base pixels, multiplied by the interface scale).

| Preference | Desktop text / spacing multiplier |
| --- | --- |
| Compact | 1 / 1 |
| Comfortable, default | 1.12 / 1.08 |
| Large | 1.25 / 1.16 |

Phone overrides already exist: at 600px and below the text scale is 1, or 1.12 for Large. At 800px and below the spacing multiplier becomes 1. Do not replace these with a whole-page scale. Changing appearance or font size is a user preference, not a way to make a screenshot pass.

New spacing follows the existing four-pixel rhythm: `--space-1/2/3/4/6/8/12` = 4/8/12/16/24/32/48 base pixels, multiplied by `--ui-space`. Prefer a small number of meaningful gaps to one-off nudges.

New radius defaults: `--radius-xs/sm/md/lg/xl` = 6/10/14/18/24px; `--radius-pill` for true pills and circles. Existing approved components retain their current radii (for example a 20px approval card). This is not an instruction to restyle them all.

At the current desktop touch-up baseline, reading width uses `--chat-width` (712 × spacing scale), assistant bubbles 556 × scale, user bubbles 482 × scale, compact cards 296 × scale. The rail is one column: the space above its destinations gives way first in a short window, then the destinations scroll, so no button is ever over another and the bell stays in sight. A focus ring in the rail is drawn inside its button, or the edge of what scrolls would cut it. The touch-up rail is 64 × scale, context panel 334 × scale; sidebar width is also user-resizable. These are maxima in available space, not fixed widths that may overflow.

Long file names truncate in lists but remain available on open; permission scopes, errors and important instructions wrap. A file the agent gave you is the exception: its name is shown whole and wraps, never truncated, since the extension at its end says what opening it does. Never clip consent text just to match a card height.

## 5. Controls, icons and layers

Use `button()`, `iconButton()`, `menu()`, the existing dialog manager and artifact dock. Do not create fake clickable divs or put a button inside another button. Icon-only actions need accessible names and visible keyboard focus. The base focus ring is 2px with an offset; do not remove it without a replacement.

A control's `aria-label` starts from the words seen on it, and what else is seen on it goes in its `aria-description`. A picture's words, such as a document's in its preview, are `aria-hidden`. A `span` or `div` with an `aria-label` needs a role: `img` for a mark, `group` for a set of controls.

A control keeps the keyboard when the page is drawn anew: by its `id`, or by its place and name. One that goes away as it's used names those to go on from in `data-focus-next`, by `id`, or by `data-focus-name` for one that has another `id` or none, and never a button or a message box with words in it: the same key pressed once more would use that. On a touch screen the keyboard is never handed on to a text box, unless it came from one: that would open the phone's keyboard. Back from a place in Settings gives the keyboard to the control that opened it, by its `id`: give a row that opens one an `id`. A choice in Settings that a button applies is a `choiceForm` (`features/settings/choice.ts`): the button is quiet, by `aria-disabled` and never `disabled`, while what's chosen is what's set, and what isn't applied yet outlives a redraw. A card that waits for the owner is said by `features/approvals/waiting.ts`, outside what's drawn anew; don't add another live region for it.

Icons are existing SVGs, centered with flex or grid. The reaction plus is **a 16 × 16 SVG inside a 32 × 32 circle**, not a text glyph with a font-baseline adjustment. Keep the circle geometrically centered. Touch hit areas may be larger than the glyph; new touch actions should use the `--control-touch` 44px minimum. The existing compact reaction row is a documented exception, not a model for every new action.

Preserve menu viewport clamping, focus return, click-outside behavior, Escape dismissing only the top layer and safe-area spacing. Hover-revealed controls must also appear on focus and remain usable without hover. Do not introduce arbitrary large z-index values. Use the established menu/dialog/dock owners.

### One action-menu style

**The bottom More menu is the visual reference for every ordinary popup action list.** Chat options, Rename / Pin / Archive / Delete, connector actions, attachments, avatar editing, Feed, Ideas, Goals, artifact actions, documents and Activity reuse `menu()` plus `src/styles/menus.css`. There are no separate sidebar, file or avatar popup themes.

Use `--menu-bg` (the composer surface), `--menu-border` (a quiet border, not the strong input border), `--menu-shadow`, the 18px `--menu-radius`, 8px padding, and a shared 10px row radius. Labels use `--text-sm`, regular weight, a 20px scaled line height, 16px SVGs and 10px icon gaps. Desktop rows use the existing More-menu spacing; coarse-pointer rows are at least 44px. Width can grow for content, is clamped to the viewport, and long labels wrap rather than overflow. Keep destructive actions readable with `--danger`, but do not turn them into solid red buttons. Disabled actions retain their disabled state and cannot be invoked.

Create group boundaries with the `separatorBefore` action option. The helper inserts a real separator; do not add a border/padding hack to the first or last row. Keyboard shortcuts are trailing `kbd` elements. A toggle must retain its check state and accessible semantics. The action-list disclosure uses native buttons and named groups; it does not give ordinary buttons incomplete ARIA menu-item behavior. The existing chat-preferences list remains a checkbox menu.

Opening with a keyboard focuses a visible item. Arrow keys, Home / End, type-to-focus, Escape and Tab must work without stealing focus from a dialog or editor. Escape closes only the menu. Clicking another menu closes the previous one. Top-layer placement and a fixed-position fallback keep menus inside the viewport, including menus opened from a document/dialog. Preserve the anchor or close the menu if it scrolls out of view. Re-anchor on content-size changes so a late or longer label cannot push the popup off-screen; detach observers when the owner closes or is removed.

**Exception:** the horizontal emoji reaction picker remains a compact pill with its centered plus. It shares neutral surface colors but is not a vertical action list. Native form selects and dialogs are also distinct controls, not new action-menu themes.

The menu ownership check applies even to historical stylesheets. Do not reintroduce `.chat-nav-row .menu-popover` colors, radii, fonts, shadows or padding in a feature file. Change the shared tokens/component and test every owner instead. Position-only rules and the documented reaction picker are permitted.

### A file the agent gave

`features/chat/file-out.ts` draws it in the chat, with the demo's `native-file-card`: **Look inside**, where the file has one, and **Download** are buttons on the card, side by side, and Download is in the menu too; `features/library/live-library.ts` on the Library page. The type is said as part of the name ("Named .md"), never as what the file is. The whole name is shown, wrapped.

**Look inside** is the only way anything of the file reaches the page, and only at the owner's press (#521). `features/chat/file-look.ts` owns the box: a line above it says it's a preview of a file from the agent, outside the part that scrolls; the words are one text node in the monospace face, through `revealedText`, in a dashed box of a fixed height. Don't render Markdown, links, pictures or HTML in it, don't give it a control, and don't style it as a card, a message or an approval. In the chat it is `aria-live="off"`, so opening it doesn't read the whole of it out. A look belongs to the page it was opened on: the chat's and the Library dialog's don't open or close each other, and the dialog's closes with it.

A block of code in a live answer (`features/chat/code-block.ts`) is framed and scrolls sideways, with Copy and Download. Its label is the language, when the fence's line names one in the list in `components/code-kind.ts` and nothing more; otherwise it is that whole line as the agent wrote it, in the monospace face, wrapped, through `revealedText`. Only the list picks the file's name. Elsewhere, where a block has no frame, the same words stand above the code. Where a fence begins and ends is decided in one place (`components/markdown.ts`), so nothing else reads fences by itself.

**A live message's words are kept as the agent wrote them, and drawn with no links.** `chatWords` in `code-block.ts` is the only place the chat draws Markdown, and it turns links off outside the demo. A new place that shows a message's words uses it, or shows them as plain text; `tests/unit/live-words.test.mjs` holds each of them to that.

**`markdown()` and `inlineText()` make no links unless they're asked to** (`links: true`). Only the demo's scripted words and Hatchling's own fixed texts ask. On a live install a page's words may be the agent's, so `[label](target)` is shown as it was written. `tests/unit/live-pages.test.mjs` draws every live page with hostile words in each field, and holds the list of files that ask: a new page goes in the first, a new caller that asks in the second.

### Files the owner gives the agent

`features/chat/file-tray.ts` owns the files beside a message and their going with it; `file-in.ts` draws them, and `file-drop.ts` takes what's dropped or pasted, in the demo too.

- **Nothing leaves the page before Send.** Then the files go one at a time, and the message once all are in: the broker tells a run of the files that were in when it started. The message stays in its box until it goes, and anything that stops the files stops it, a new conversation included.
- **What waits is what starts the agent, not the file.** A file that's in stays in, and the next run that answers the owner is told of it, whatever became of the message it was to go with. So the app keeps the files no such run was told of yet, and one that holds a secret, or whose end nobody knows, has everything that would start a run wait for the owner's word. What they said of a file is kept by the file. The broker tells no run of a file with a secret before that word either: the tray has it told of each one allowed (`answer_file`, with a yes), and what waits goes once it answered. Only the tray sends that, by the owner's press, never as a Command. That's for a file that's in already. It doesn't keep the agent from finding that one in its inbox, so no words here may say so.
- **A file that waits for the owner's yes isn't in the inbox** (`file_in_waits`, `file_held`), and no run can reach it, so it holds nothing back but the first message after it, which is likely about it. That one waits in its box for the yes, goes without the file by Send without it, and stays in the box when the file isn't given. `features/chat/file-waits.ts` has its card and its answers for the chat, the Library and the note above the message box: first that the agent can't reach it, then what each answer does. One allowed there isn't asked about again. Its answers count once they've stood still for half a second, as an approval's do. That it was given, wasn't, or can't be reached is said only on the broker's own word: an answer nobody heard back from is `unsure`, with nothing to press, and so is its message, till the broker says (the rule is at the top of `adapters/live/inbox.ts`, and `live-waiting-table.test.mjs` has every state by everything that can happen). Two files of one name are told apart by when they were given (`apart`), and each button says its file's name to who hears it alone. What's kept back for a file doesn't outlive a reload: the file still waits then ([#1525](https://github.com/undergroundrap/hatchling/issues/1525)), but a message sent after it goes without waiting.
- **One check for every way to start it, where actions are sent.** `adapters/live/starts.ts` says of each action whether it starts the agent, and `LiveClient.request` asks the tray before it sends one that does. A message in its box or the outbox waits; a call that's on is heard as silence from then on, though what was being said as the file landed still goes; anything else pressed, as Keep going or Call, is refused in words that point to the question, and pressed again after it. Don't check in a button: a new action doesn't compile until it's said there which it is.
- **The outbox also waits while a file is on its way in, and, for ten seconds at most, after a reconnect until what was missed is in.** Not heard by then, a file may have been missed, and the owner is asked. What the agent was doing before the connection went isn't trusted after it.
- **A card a file, above the message box:** its picture with its ending, its name through `revealedValue` on at most two lines, its size, and how it goes. Taking it away is on the card until its last part is sent, and a message going with it stays in its box then. No picture or word of what's in the file is shown.
- **One note under the cards** says where they are and what can be done: Don't send yet always, but for a message in the outbox, which is held back there; Send now while the message waits for the agent to finish; Remove the file and Send anyway when a file holds a secret. For something pressed it's Go on anyway and Not now, and for a call that's on, Go on anyway: the way out of that is ending the call. The note is drawn anew with the page, so it has no role: `features/approvals/waiting.ts` says each stage once, and the question as it says a card that waits. A toast says it too where its chat isn't in view.
- **In the chat a file is a card on the owner's side**, where the broker put it. The broker doesn't say which message a file came with, so the app doesn't either: the order shows it.
- **After a card or a note's button goes, the keyboard is on the list of files, or on the composer itself,** which no key uses; never on Send or the message box.

## 6. Loading is part of the component

A skeleton reserves the shape of content that is **actually unavailable**. It is not a decorative effect shown on every navigation.

| State | Required treatment |
| --- | --- |
| Initial unavailable content | Keep navigation and headings, show a named loading status and matching skeleton shape |
| Available cached content refreshing | Keep readable content; show a small updating notice, no replacement skeleton |
| Some text or images ready | Render ready parts; only missing parts stay placeholders |
| Streaming assistant text | Show received text; do not cover it with an entire fake paragraph |
| Loaded but empty | Explain the empty state and a useful action; no endless skeleton. A chat is empty only when `ctx.delivery.standing(id)` is `read` |
| Load failure | Stop animation; explain what failed and offer a scoped retry when safe |
| Slow read | Say it is taking longer; keep the workspace usable; do not invent percentages or success |
| Retry | Preserve scope, metadata, drafts and selections; do not reset the whole workspace |

How long it is until something planned is said by `nextRunNote` (`features/schedule/next-run.ts`), beside the time itself: in a few words that change once a minute, without drawing the page again, and only while the app is connected, the list was read and it's known whether Hatchling is paused. It counts from Hatchling's clock where that's known, and otherwise from this device's, which it then says: **in 28 minutes, by this device's clock**. It never says **Overdue** by this device's clock alone. Its line is for the eye alone, moves only with the words, and isn't there where the time before isn't known.

A command in one of Hatchling's own sentences is written between backticks and shown through `withCommands` (`components/commands.ts`), which sets it as code. It knows them by a list, as the same places show words that may be the agent's: a new command goes in the list, and a unit test says when one is missing.

Use `skeletonContent('ideas' | 'feed' | 'library' | 'document' | 'chat')` for decorative shapes, or `loadingRegion(label, kind)` for a named busy region. Library shapes support both grid and list. On a live install, `listStanding(ctx, ...)` (`features/connection/standing.ts`) says where a page's list stands, above any rows it still has: **Loading your goals…** in sight, and after ten seconds that it's slow; that it couldn't be read, with **Try again**; or, without a connection, the connection's own words and its way back, with **What you see here is what was last read.** when something is. None of these is ever shown as an empty list, and nothing is counted or offered that isn't known. A page with more than one list says the connection once, with `connectionNote(ctx, ...)`. **Try again** (`tryAgain` in `components/content-state.ts`) says **Trying…** and does nothing more while it reads, says after ten seconds that it's slow, keeps the keyboard, and says when it failed again, until its button leaves the page; the port's `retry()` shares one read among all who ask. Every bar uses the same neutral `--skeleton-base`, stable dimensions and rounded treatment. Width variation is deterministic; no random layout shifts on re-render.

The low-key pulse is 1800ms, enabled **only** when reduced motion is not requested. Reduced motion keeps a static shape. Status labels stay opaque and readable. Do not add a second shimmer animation per page.

The image component uses actual image `load` / `error` events, handles cache hits, and reserves a frame through loading, success and error. For a known aspect ratio supply width and height. For unknown dimensions it reserves a square or the parent's thumbnail frame and contains the image; do not claim an unknown size is known. Full viewers may contain Retry; thumbnails show an error affordance and open the retry-enabled viewer instead of nesting controls.

Image watchdogs start when an eager image is requested or a lazy image reaches the viewport. After 20 seconds without a result the UI offers recovery rather than pulsing forever. Retrying reloads only that image and keeps its original URL (no cache-busting signed URLs). Detached pending images clean up their listeners, observers and timers. A timed-out image is a failed preview, not evidence that the artifact was deleted.

Fast operations are never forced to wait for a skeleton. Non-demo content-operation notices use a 120ms reveal threshold; successful operations settle immediately. Image pulse reveal also has a short delay. No minimum skeleton hold time is imposed.

### A long chat

Only a part of a chat is drawn (#1407): its last 40 messages as it opens, and 40 more each time the owner nears either end of what's drawn. Those are added to the chat that's there (`growChat`), so what's being read, selected, dragged or has the keyboard stays the same element; never draw the page anew because the owner scrolled. What's far away goes the next time the page is drawn anew for another reason: then at most 160 messages stay, or as many as a very tall window needs. `src/app/chat-part.ts` owns which, `src/app/chat-place.ts` what stays in sight.

So nothing may look a message up in the page alone: `ctx.showMessage(id)` draws the part it's in and returns its row, and the chat's messages are in `ctx.state`, all of them. "Show earlier messages" and "Show later messages" are for the keyboard and a screen reader, and take the keyboard to the first message they add; scrolling does the same without a press. Messages added this way aren't news: the log is quiet while they come. The end of what's drawn isn't the chat's end while later messages are left out: the way to the latest stays, and new words don't pull the owner down.

### The chat's working line

While a chat run is working, the line above the composer says the step the run is on and the time since the owner asked: **Asking the model · 45 s**. Live, the step is the broker's word for what kind of thing is being done, in the three words a status title has; until the broker has said, it is **Working on it**. Never show a command, a path, a page or the model's own thinking there, and never a percentage or a bar: nothing knows how long a model will take.

The time is real, counted from the event that began the task (`elapsedSince` in `src/components/elapsed.ts`), and is written as `45 s`, `2 min 5 s`, `1 h 4 min`. It updates its own text each second without re-rendering the chat, stops when it leaves the page, and is hidden from assistive technology: the status beside it is announced when the step changes, not once a second. It is text, not motion, so reduced motion changes nothing about it.

### The composer's context ring

Under the composer, a small ring says how full the chat's last answer got, and the model sits beside it as a chip (WO-056, #766).

- **The ring:** its arc is the share of the model's window used, and its label is that percentage. It turns to `--attention` at 90%. It's a `details.menu` like every popup: the floating layer places its panel, and Escape or Tab closes it back to the ring. Its accessible name, and its tooltip, are the exact numbers ("8.3K of 64K tokens of context (13%) used on the last answer").
- **The panel:** the headline ("13% used · 8.3K of 64K") and a bar. Then what filled the window (Conversation, Tools, Memory, System), each marked **about**, since the broker splits the model's exact total by size. Then **Free**, which is exact, and one line saying how the numbers are made.
- **The chip** says the model your next message goes to, and how hard it thinks when that isn't left to the model ("gemma4:12b · high"). Its tooltip says where that model answers, and which one answered last when it was another. Its menu has the one action-menu style, with checked rows as the chat-preferences list has: the server's models, the other servers set up, how hard to think (the five usual levels, and the one in use when it's another), and **Model settings**. The model and level in use are checked. Switching to another server asks first, in Settings' own words, so the chip never makes it easier for words to leave the machine. It's there before a chat's first answer. Until the app has read the model, the chip is the model that answered, and opens the model setting.
- **The ring's panel and the chip's menu stay open through a redraw**, on the same row, without arriving again: an answer being written redraws the chat about twice a second. Nor does a redraw land between a press and its release, so a click always reaches what was pressed.
- **Each chat's ring shows its own last answer**, never another chat's.

Every number is the broker's, never the app's estimate. Without a known window there's no ring arc, no bar and no Free row; without the broker's split, the panel says what filled it isn't known. The local preview shows a sample in every chat, with no scenario to choose.


Chat skeletons are driven by the existing history phase. Feed generation tracks its actual pending command and preserves a loaded edition. Chat attachments, library images/video posters, feed images and opened image viewers use real browser image events.

Ideas, Feed first-load, and library resource-delay/error examples are explicit **local preview scenarios**. The frozen `AppState` supplies those collections synchronously, so normal navigation renders them immediately. `ContentLoading` is view state, **not a backend readiness API**. The document skeleton is a reusable component example; it does not delay or replace an already-loaded editor. A live adapter needs a reviewed readiness mapping before these surfaces can represent remote first-load status.

Use Ctrl/Cmd + Shift + D → **Loading & skeletons** to inspect the examples. They are labeled as previews, settle after six seconds or offer End preview, and do not change stored content. Failure examples have an explicit retry. They must never be enabled silently in live mode.

### Accessible loading semantics

Decorative bars have `aria-hidden="true"` and no controls. Mark the relevant content region busy, not the entire app. Keep one polite status **outside** that busy region so it is not deferred with the unfinished content. Reset busy state on both success and failure. Ordinary loading must not steal focus; only an explicit user action may reposition it. Do not announce a dozen image thumbnails individually.

Technical basis: MDN's [ARIA: aria-busy](https://developer.mozilla.org/en-US/docs/Web/Accessibility/ARIA/Reference/Attributes/aria-busy) explains deferred updates; [prefers-reduced-motion](https://developer.mozilla.org/en-US/docs/Web/CSS/Reference/At-rules/@media/prefers-reduced-motion) explains the motion preference; [HTMLImageElement.complete](https://developer.mozilla.org/en-US/docs/Web/API/HTMLImageElement/complete) notes that a broken image may also report complete. These references were consulted on 25 September 2026. Consult these with the actual component code rather than treating an animation as evidence of readiness.

## 7. Delivery, approvals and honest copy

Use these established terms consistently:

| Condition | Label / next action |
| --- | --- |
| Not dispatched, waiting for connection | **Queued** |
| Dispatch in progress | **Sending…**, softened bubble, opaque status |
| Authoritative acceptance | **Sent**; this is not a recipient read receipt |
| Definite rejection | **Not sent** → Retry / Edit / Copy / Remove |
| Delivery uncertain | **Delivery not confirmed** → Check status; no blind resend |
| Permission awaiting review | **Task approval needed**; exact request, reason and scope |
| Permission decision saving | **Saving your decision**; disable repeated actions |
| Permission response uncertain | **Decision not confirmed** → Check status, not a replay |
| Answer reached a request that had closed | **Answer not taken**; say why, that nothing was decided and nothing will be done → Approvals history / Dismiss |

A task approval that carries the request's fields (WO-027) lists them in the card, above the scope: what the broker resolved first, then the agent's own words, each agent field labeled **From the agent**. Values are inert text, isolated for direction, whole (they wrap, never truncate), and every hidden or direction-control character is shown as its code point (`⟨U+202E⟩`). Agent text never becomes a button, a label or a notification. A site the agent asks to read (WO-028) may also offer **Allow for task** (until the agent's session ends) and **Allow always** (kept until revoked under Permissions → Websites); a request offers only the scopes it states, and the app refuses any other before sending. Where the broker keeps a list, a site's card also offers **Block for good** (WO-077), as a quiet text button under **Review scope**, after the scope's text: it's more than an answer to this request, so the row of answers stays what decides it. The rows of the sites the owner allowed or signed in to offer it too. A dialog says what it covers before it's made, in a sentence of its own when a leading `www.` is left off, and it's lifted under Permissions → Websites.

Keep uncertainty explicit. “Dismiss” is not “Cancel the original action.” Permission approval is never silently queued while offline. A purchase must open the existing complete quote; generic Allow does not bypass purchase review. Expired and withdrawn requests stay in history without live approval controls, and leave the queue when the broker closes them. An answer that arrives after that is never shown as taken: the request's place says nothing was decided, until dismissed. The newest request leads the queue.

Errors should name the failed thing, say what remains safe, and offer the next action. Prefer “This conversation couldn’t load. Try again; your draft will stay here.” to raw transport errors or a vague “Oops.” Do not insert real account names, news claims or copied report text into the synthetic examples.

## 8. Motion and accessibility review

Use `--motion-fast` (140ms), `--motion-standard` (180ms) and `--motion-ease` for new short interactions. Existing profile / panel motion has its own approved timing and cancellation; reuse it instead of changing everything to these values. Animate a changed state, not each unrelated snapshot. Never use motion or color as the only indication.

**A page drawn anew** moves only what changed, and `src/app/page-motion.ts` owns it. Another page comes into view and its rows settle in one after the other, 26ms apart; those after the eighth come with it. On the same page a row that comes settles in, the others glide to their new places, and a new message at the chat's end rises. The mark behind the page's name slides along the rail. A row takes part by `data-motion`, a name that stays its own through every redraw: give each card in a list one, and the headings between them, or they jump while the cards glide. A redraw makes every element anew, so the motion goes by that name and goes on where it was; what turns without end (a spinner, the working mark) goes by one clock for the same reason. Older messages that are read in, another chat, and a message that waited and was then sent don't start anew.

`motion.css` owns how things answer a press and come up: what's in a button goes down at once and springs back, never its box, which would slip from under a pointer at its edge (`design:check` refuses that), a menu grows out of what opened it, a dialog and a notice rise with the same spring, `--motion-spring`. It's for things that arrive or glide, not for color. Only `transform`, `translate`, `scale`, `rotate` and `opacity` move. With reduced motion none of it does, also when it's switched on meanwhile. A card's hover doesn't move the card: a redraw would read that as a new place.

**The agent's picture** wears a ring of three arcs that turn while its status is `working`. The status words say the same. With the keyboard on the picture the ring gives way to the keyboard's own.

**The SOUL and MEMORY covers** are the one thing that moves all the time (#1377). Large soft shapes drift, 24 to 31 seconds a way, under a fine grain, and one sweep of light crosses a cover once its file changed. `features/context/cover-art.ts` owns the motion and `workspace.css` the shapes; the same art goes through every redraw, so a redraw never restarts it. It's still with reduced motion, while the panel is closed or the cover is scrolled away, and while the window is out of sight. Only `transform` and `opacity` are animated. A cover is 190 × 170px with words of 20, 13 and 17px and a 24px heart, all 1.12 times that at Large. Its white words keep 4.5:1 on every colour it can show, grain and light on it: `cover-contrast.test.mjs` works that out and `tests/e2e/test_covers.py` measures it, so nothing may lighten a cover, on hover either.

**A call that's on** (#1376) shows the agent's picture in a ring, the round buttons (mute, stop, hang up) and the words of what it's doing. `callForm` in `features/chat/call.ts` picks one of three forms by the room there is, and `call.css` draws them:

| Form | Where | What |
| --- | --- | --- |
| `card` | A window over 800px with at least 540px for the page | At the top right of the page, or beside the agent's panel. The page keeps clear of it, so it covers no words. |
| `top` | The chat with less room, as on a phone | The picture at the top centre, larger than without a call, over the buttons and the words. |
| `row` | A phone's other pages, a low window, and over a document, panel or list that covers the page | One row, at the top of the page or the foot of what covers it. |

Each state's ring has a shape of its own as well as a colour: thin (starting), whole (listening), a comet on a thin line (working), two arcs that stand still (waiting for your answer, or to be done in another chat), double (speaking), dotted (muted). Muted also puts a mark on the picture, whatever the call is doing. Two things move, and `features/chat/call-ring.ts` owns both: the comet goes round while it works, and a halo behind the ring follows the sound really played while it speaks, or really heard while it listens. The loudness is worked out from the sound the page has already, goes no further than the halo's size, and isn't measured once the call ends, while you're muted, while the window is out of sight, or with reduced motion: then only the ring changes. Only `transform` and `opacity` are animated, and a redraw keeps the same ring. Only the words scroll, however long they are: the picture and the buttons are always in sight, and Hang up is in one place all through a call. A row stacks by its own width, not the window's. In a wide window the Call button is at the chat's top right, where the card then comes, and on a phone in the composer.

Test dark and light, normal and reduced motion, all three interface sizes, keyboard-only operation, long labels and narrow containers. The existing contrast tests validate token pairs, not every possible rendered composition. DOM/browser assertions are not a screen-reader certification; manual assistive-technology review remains a separate release activity.

`tests/e2e/test_accessibility.py` runs axe-core over each page in both themes, wide and narrow, and does what the owner must be able to do with the keyboard alone. A new page or panel adds its state to `STATES` there.

## 9. Mobile direction, deliberately deferred

Keep the current responsive layout working. The supplied phone references suggest a simple bottom area switcher, an overlay chat list, a prominent page title, open editorial rows, artifact category filtering, a bottom overflow sheet and document controls with the reading surface protected. The screenshot's address bar, time, battery, back button and tab bar belong to the browser/OS, not Hatchling.

This pass does **not** replace navigation, implement a new bottom tab system or copy the mobile page proportions. When that work is requested, review safe areas, dynamic viewport height, the on-screen keyboard, drawer focus, long lists, touch actions and approval/composer stacking together. Continue checking 320px and 390px layouts now for regressions, not claiming mobile parity or an iOS Safari test.

## 10. Change process and gates

Before editing, identify the owning component and the UX state that changes. Reuse before adding. For an exception, record why the existing pattern cannot work in `DECISIONS.md`; a new token belongs in `tokens.css` and in the small machine-readable contract at `docs/DESIGN-TOKENS.json`.

Run:

```sh
npm run design:check
npm run check
npm run test:e2e
npm run test:smoke
npm run test:agent
```

Capture the **actual app** after a build in normal, loading, error, populated and cached-refresh states as applicable. Use `tests/e2e/test_loading.py` for loading captures and controlled image loading/failure fixtures. Test one ordinary chat, the plus picker, a pending approval, a failed/uncertain send and an open document after a shared-component change. Use `docs/UI-CHECKLIST.md` for review.

`design:check` checks that the guide, agent instructions, referenced tokens and stylesheet manifest agree. It rejects raw colors, ad-hoc font families and CSS zoom in new family stylesheets. Legacy CSS is explicitly grandfathered for the general raw-color scan; the shared menu-ownership rule applies to every stylesheet. This is a focused regression guard, not proof of visual consistency or a full CSS linter. Do not expand the legacy exemption to make a new feature pass.

Do not rebaseline `PROTOCOL-LOCK.json` or `FRONTEND-LOCK.json`. The original presentation audit still reports authorized UI changes. Report actual test commands, counts and environment limits. Deliver edited source plus both builds; do not substitute an illustrative image for working code.

## 11. Preview delivery and host limitations

Deliver actual source plus both compiled builds. `dist/hatchling-standalone.html` is a self-contained interactive **local preview**, not a hosted live-service URL. `dist/index.html` is the module build and must be served, for example with `npm run preview` from the supplied folder (Node is needed, dependency installation is not needed for serving the existing build).

`writeRouteHash()` preserves ordinary browser history but treats denied history access in opaque-origin iframe / attachment previews as nonfatal. The selected view still renders from local UI state. Do not change the parent window, sandbox attributes, CSP or production permissions to make a preview work. Back/forward URL history cannot be promised in a host that denies it. The preview fallback provides opening instructions when JavaScript is blocked; it is replaced on normal bootstrap. A file viewer that does not execute scripts cannot become a working app through CSS. Test the compiled document in a real script-enabled sandbox, not only in `set_content` at the top level.
