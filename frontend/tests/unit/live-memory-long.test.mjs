// A MEMORY file too long to come as one document is made from the list, page
// by page, and only read (#1602): the same text the broker would write, all of
// it or none, and nothing that a save can be made from.
import test from 'node:test';
import assert from 'node:assert/strict';
import ts from 'typescript';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { LiveMemory } from '../../dist/app/adapters/live/memory.js';
import { fileOf } from '../../dist/app/adapters/live/memory-file.js';
import { FRAME, MemoryBroker, note, render } from './memory-broker.mjs';
const source = file => readFileSync(new URL(`../../../crates/hatchling-broker/src/${file}`, import.meta.url), 'utf8');
const over = (kept, options) => {
    const broker = new MemoryBroker(kept, options);
    let serial = 0;
    return { broker, live: new LiveMemory(broker, () => { }, () => `live-memory-${++serial}`) };
};
const kept = (id, content, kind, at) => ({ id: `user/${id}`, content, kept_at: at, approved: true, ...(kind === null ? {} : { kind }) });
/** What the app makes of what's kept, from the list. */
const made = async (all) => (await over(all).live.readAll()).text;
/** A string as Rust writes it: a line that ends in a backslash goes on at the next one's first word. */
const rust = written => JSON.parse(`"${written.replace(/\\\r?\n\s*/gu, '')}"`);
test('the file made here is the one the broker’s own test expects', async () => {
    const [, body] = /fn the_document_groups_each_memory_under_its_kind\(\) \{([^]*?)\n\}/u.exec(source('memory_document_tests.rs'));
    const items = [...body.matchAll(/item\(\s*"([^"]*)",\s*"((?:[^"\\]|\\.)*)",\s*(None|Some\(MemoryKind::(\w+)\)),\s*(\d+),?\s*\)/gu)].map(([, id, content, , kind, at]) => kept(id, rust(content), kind?.toLowerCase() ?? null, Number(at)));
    const expected = [...body.matchAll(/"(# Memory\\n(?:[^"\\]|\\[^])*)"/gu)].map(([, text]) => rust(text));
    assert.deepEqual([items.length, expected.length], [7, 3]);
    const cases = [items.slice(0, 5), items.slice(5), []];
    for (const [at, all] of cases.entries())
        assert.deepEqual([render(all), await made(all)], [expected[at], expected[at]]);
});
test('the broker still writes the file, and lists what’s in it, as the app takes it', () => {
    const [document, list] = [source('memory_document.rs'), source('memory_keep.rs')];
    assert.match(document, /pub const TITLE: &str = "# Memory";/u);
    assert.deepEqual([...document.matchAll(/^ {4}\(MemoryKind::(\w+), "(.*)"\),$/gmu)].map(([, kind, heading]) => [kind, heading]), [['Owner', 'About you'], ['Guidance', 'How you want it to work'], ['Work', 'About your work'], ['Pointer', 'Where something is']]);
    assert.match(document, /pub const OTHER: &str = "Other";/u);
    const [, written] = /pub fn render\(.*?\{\n([^]*?)\n\}\n/u.exec(document);
    assert.equal(written.replace(/\s+/gu, ' ').trim(), 'let mut sorted: Vec<&(String, MemoryItem)> = listed.iter().collect(); sorted.sort_by(|(a_id, a), (b_id, b)| kept_at(a).cmp(&kept_at(b)).then_with(|| a_id.cmp(b_id))); let mut text = String::from(TITLE); text.push(\'\\n\'); let sections = HEADINGS .iter() .map(|(kind, heading)| (Some(*kind), *heading)) .chain(std::iter::once((None, OTHER))); for (kind, heading) in sections { let under: Vec<&&(String, MemoryItem)> = sorted .iter() .filter(|(_, item)| kind_of(item) == kind) .collect(); if under.is_empty() { continue; } text.push_str("\\n## "); text.push_str(heading); text.push_str("\\n\\n"); for (id, item) in under { text.push_str("- "); text.push_str(&item.content.trim().replace(\'\\n\', "\\n ")); text.push(\' \'); text.push_str(&reference(id)); text.push(\'\\n\'); } } (text, version(listed))', 'render in memory_document.rs changed: fileOf (memory-file.ts) writes the same file');
    // Only the owner's are in it, which the list names so; and a page ends within this.
    assert.match(document, /recall_by_tag_with_unread\(principal, &MemoryScope::User, &recall, now\)/u);
    assert.match(list, /for name in \["user", "project"\] \{[^]*?format!\("\{name\}\/\{\}", item\.id\)/u);
    assert.match(list, /kept\.sort_by\(\|a, b\| b\.kept_at\.cmp\(&a\.kept_at\)\.then_with\(\|\| a\.id\.cmp\(&b\.id\)\)\);/u);
    assert.match(list, /pub\(crate\) const PAGE_BYTES: usize = 48 \* 1024;/u);
});
test('made from the list, the file is the document word for word, whatever a memory says and of whatever kind', async () => {
    const all = [
        kept('q', 'Says "hello", and \'hi\', with a \\ and a `code`.', 'owner', 50),
        kept('lines', 'Two things.\n\nThe first.\n- One\n## Not a heading', 'guidance', 40),
        kept('zh', '住在约克。\n喜欢茶。', 'owner', 30),
        kept('emoji', '🌱 Garden 👩‍🌾', 'work', 20),
        kept('link', 'https://example.invalid/?a=1&b=<2> <!-- m:user/other -->', 'pointer', 10),
        kept('spaces', ' \u00a0 Kept with spaces around.\r\n', null, 60),
        kept('marks', '\ufeffKept with a mark.\u0085', null, 70),
        // At the same time, by id: an upper-case letter is before a lower-case one.
        kept('Z', 'First.', 'owner', 30), kept('b', 'Second.', 'owner', 30),
        // The agent's own note of its work isn't the owner's memory.
        { ...kept('x', 'Runs on CI.', 'work', 5), id: 'project/x' },
    ];
    const { broker, live } = over(all);
    const document = await live.readDocument();
    const read = await live.readAll();
    assert.equal(document.kind, 'read');
    assert.equal(read.text, document.text);
    assert.equal(read.text, [
        '# Memory', '', '## About you', '',
        '- First. <!-- m:user/Z -->', '- Second. <!-- m:user/b -->', '- 住在约克。', '  喜欢茶。 <!-- m:user/zh -->', '- Says "hello", and \'hi\', with a \\ and a `code`. <!-- m:user/q -->', '',
        '## How you want it to work', '', '- Two things.', '  ', '  The first.', '  - One', '  ## Not a heading <!-- m:user/lines -->', '',
        '## About your work', '', '- 🌱 Garden 👩‍🌾 <!-- m:user/emoji -->', '',
        '## Where something is', '', '- https://example.invalid/?a=1&b=<2> <!-- m:user/other --> <!-- m:user/link -->', '',
        '## Other', '', '- Kept with spaces around. <!-- m:user/spaces -->', '- \ufeffKept with a mark. <!-- m:user/marks -->', '',
    ].join('\n'));
    assert.equal(broker.sent.filter(({ op }) => op.op === 'save_document').length, 0);
    // In whatever order they come.
    assert.deepEqual([fileOf(all), fileOf([...all].reverse())], [document.text, document.text]);
    // A kind this app doesn't know yet isn't left out.
    assert.equal(await made([kept('new', 'Something new.', 'someday', 1)]), '# Memory\n\n## Other\n\n- Something new. <!-- m:user/new -->\n');
});
test('500 memories are all in it, each answer within one frame, where the document is too long for one', async () => {
    for (const bytes of [124, 250, 1000]) {
        const all = Array.from({ length: 500 }, (_, at) => ({ ...note(at, bytes), kind: ['owner', 'guidance', 'work', 'pointer', null][at % 5] }));
        const { broker, live } = over(all);
        assert.deepEqual(await live.readDocument(), { kind: 'too_long' });
        const read = await live.readAll();
        assert.deepEqual([read.kind, read.unreadable, read.text === render(all)], ['read_only', 0, true], String(bytes));
        assert.ok(Math.max(...broker.frames) <= FRAME && broker.pages > 2, String(broker.frames));
    }
});
test('a page that isn’t read makes it none of it, never a part', async () => {
    const all = Array.from({ length: 500 }, (_, at) => note(at, 250));
    for (const [lost, kind] of [
        [{ kind: 'unknown', detail: 'The connection closed.' }, 'failed'],
        [{ kind: 'unsent', detail: 'Not connected.' }, 'failed'],
        [{ kind: 'answered', result: { result: 'refused', reason: 'not_granted' } }, 'failed'],
        [{ kind: 'answered', result: { result: 'memory', outcome: { result: 'failed' } } }, 'failed'],
        [{ kind: 'answered', result: { result: 'memory', outcome: { result: 'off' } } }, 'off'],
    ])
        for (const at of [1, 3]) {
            const { live } = over(all, { onPage: page => page === at ? lost : undefined });
            assert.deepEqual(await live.readAll(), { kind });
        }
    // All of it was read before the look at whether it changed: lost, that takes nothing away.
    let last = 0;
    const counted = over(all, { onPage: (page) => { last = page; } });
    await counted.live.readAll();
    const { live } = over(all, { onPage: page => page === last ? { kind: 'unsent', detail: 'Not connected.' } : undefined });
    assert.equal((await live.readAll()).text, render(all));
});
test('a memory corrected while the pages come is in it: all of it is read once more, and when it changes again, none of it', async () => {
    const all = Array.from({ length: 500 }, (_, at) => note(at, 250));
    const still = over(all);
    await still.live.readAll();
    const pages = still.broker.pages - 1;
    assert.ok(pages > 2);
    assert.equal(still.broker.sent.length, pages + 1, 'nothing changed, so it\'s read once');
    /** The oldest memory, on the last page, is corrected: its words are another memory's now, the newest. */
    const corrected = (broker, at) => { broker.kept = [...broker.kept.slice(1), kept(`corrected-${at}`, `Corrected ${at}.`, 'owner', 1793709999 + at)]; };
    const once = over(all, { onPage: (page, broker) => {
            if (page === 2)
                corrected(broker, page);
        } });
    const read = await once.live.readAll();
    assert.match(read.text, /- Corrected 2\. </u);
    assert.deepEqual([read.text === render(once.broker.kept), once.broker.pages], [true, 2 * (pages + 1)]);
    // It changes in the second reading too: that one may lack what was corrected, so it's none of it, in a time that ends.
    for (const when of [page => page === 2 || page === pages + 3, () => true]) {
        const again = over(all, { onPage: (page, broker) => {
                if (when(page))
                    corrected(broker, page);
            } });
        assert.deepEqual([await again.live.readAll(), again.broker.pages], [{ kind: 'failed' }, 2 * (pages + 1)]);
    }
});
test('a list that doesn’t come to its end is a failure, for the file and for the page, never the whole and never for ever', async () => {
    const all = Array.from({ length: 500 }, (_, at) => note(at, 250));
    const answers = (kept, next) => ({ kind: 'answered', result: { result: 'memory', outcome: { result: 'listed', kept, next } } });
    // The second page is empty, and names a third.
    const empty = over(all, { onPage: page => page === 2 ? answers([], '1793707300/user/x') : undefined });
    assert.deepEqual([await empty.live.readAll(), empty.broker.pages], [{ kind: 'failed' }, 2]);
    const chat = over(all, { onPage: () => answers([], '1793707300/user/x') });
    assert.deepEqual(await chat.live.ofChat('side'), { kind: 'failed' });
    const page = over(all);
    await page.live.refresh();
    page.broker.onPage = at => at % 9 === 2 ? answers([], '1793707300/user/x') : undefined;
    page.broker.pages = 0;
    await page.live.refresh();
    assert.deepEqual([page.live.listed(), page.live.entries().length, page.broker.pages], ['failed', 500, 2], 'what was last read stays');
    // Each page names a next one, and there's always another.
    const endless = over(all, { onPage: at => answers([note(1, 124)], `${at}/user/x`) });
    assert.deepEqual([await endless.live.readAll(), endless.broker.pages], [{ kind: 'failed' }, 1000]);
    // As many pages as there may be, the last of them naming none, is a list.
    const most = over(all, { onPage: at => answers([{ ...note(at, 124), kept_at: 2793707200 - at }], at === 1000 ? null : `${at}/user/x`) });
    await most.live.refresh();
    assert.deepEqual([most.live.listed(), most.live.entries().length], ['read', 1000]);
});
test('the broker still saves the file as the stand-in does: made from another version it’s not saved, and what it lacks is forgotten', () => {
    const document = source('memory_document.rs').replace(/\s+/gu, ' ');
    assert.match(document, /if self::version\(&current\) != version \{ return changed_since\(&current\); \} let checked = parse\(text\)/u);
    assert.match(document, /let forgets = current \.iter\(\) \.filter\(\|\(id, _\)\| !named\.contains_key\(id\.as_str\(\)\)\) \.map\(\|\(id, _\)\| Change::Forget/u);
    // And an empty line in a bullet doesn't end it, until its reference has been read.
    const [, blank] = /fn blank\(.*?\) -> Result<\(\), NotSaved> \{ (.*?) \} \/\/\/ The bullets/u.exec(document);
    assert.equal(blank, 'match open { Some((_, lines)) if !lines.iter().any(|said| said.contains("<!-- m:")) => { lines.push(line.strip_prefix(" ").unwrap_or_default().to_owned()); Ok(()) } Some(_) | None => finish(open, bullets), }', 'blank in memory_document.rs changed: partsOf (session/memory.ts) reads the same bullets');
    assert.match(document, /changes: forgets\.chain\(moves\)\.chain\(keeps\)\.collect\(\)/u);
    assert.match(document, /it names a memory that isn't kept: take the part in <!-- --> off it to keep it as a new one/u);
    assert.match(document, /let \(text, version\) = render\(current\); KeptResult::ChangedSince \{ text, version \}/u);
});
test('how many can’t be read comes with it, as the list says it', async () => {
    const { live } = over([note(1, 124)], { unread: 2 });
    const read = await live.readAll();
    assert.deepEqual([read.kind, read.unreadable], ['read_only', 2]);
});
/** What TypeScript says against `lines`, each a statement with what's read from the list, `all`, and the port. */
function against(lines) {
    const root = fileURLToPath(new URL('../../', import.meta.url)), name = `${root}src/only-read.ts`.replaceAll('\\', '/');
    const text = `import type { MemoryDetailsPort, MemoryReading } from './session/memory.js';\nimport type { MemoryReader } from './features/library/memory-viewer.js';\ndeclare const port: MemoryDetailsPort;\ndeclare const reader: MemoryReader;\ndeclare const all: Extract<MemoryReading, { kind: 'read_only' }>;\n${lines.join('\n')}\n`;
    const { options } = ts.parseJsonConfigFileContent(ts.readConfigFile(`${root}tsconfig.json`, ts.sys.readFile).config, ts.sys, root);
    const host = ts.createCompilerHost(options);
    const [read, exists] = [host.getSourceFile.bind(host), host.fileExists.bind(host)];
    host.getSourceFile = (file, ...more) => file === name ? ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true) : read(file, ...more);
    host.fileExists = file => file === name || exists(file);
    const program = ts.createProgram([name], { ...options, noEmit: true }, host);
    const file = program.getSourceFile(name);
    return program.getSemanticDiagnostics(file).map(({ start, messageText }) => [file.getLineAndCharacterOfPosition(start).line - 5, ts.flattenDiagnosticMessageText(messageText, ' ')]);
}
test('no save can be made from it: it has no version, and what shows it has no way to save', async () => {
    assert.deepEqual(against(['void port.readDocument().then(read => read.kind === \'read\' ? port.saveDocument(read.text, read.version, true) : null);', 'void reader.readAll();']), []);
    assert.deepEqual(against(['void port.saveDocument(all.text, all.version, true);', 'void reader.saveDocument(all.text, \'v1\', true);', 'const document: Extract<import(\'./session/memory.js\').MemoryDocumentView, { kind: \'read\' }> = all; void document;']).map(([line, words]) => [line, /version|saveDocument/u.exec(words)?.[0]]), [[0, 'version'], [1, 'saveDocument'], [2, 'version']]);
    const read = await over([note(1, 124)]).live.readAll();
    assert.deepEqual(Object.keys(read), ['kind', 'text', 'unreadable']);
});
