// A stand-in for the broker's owner's memory, as far as the MEMORY file is read
// from it: `document` as memory_document.rs writes it (`render`) and `list` in
// pages as memory_keep.rs gives them (`page`), each answer within one frame; and
// `save_document` as memory_document.rs plans and makes it (`parse`, `plan`,
// `save_checked`), which forgets each memory that its text doesn't name.
// live-memory-long.test.mjs holds it to the broker's own source and to what the
// broker's own test expects.
import { createHash } from 'node:crypto';
export const FRAME = 64 * 1024;
const PAGE = 48 * 1024;
const HEADINGS = [['owner', 'About you'], ['guidance', 'How you want it to work'], ['work', 'About your work'], ['pointer', 'Where something is'], [null, 'Other']];
/** Rust's `trim`: JavaScript's leaves U+0085, and takes U+FEFF, which is no space. */
const trim = words => words.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, '');
/** The MEMORY file of what's `kept`, as the broker writes it. */
export function render(kept) {
    const sorted = [...kept].filter(({ id }) => id.startsWith('user/')).sort((a, b) => a.kept_at - b.kept_at || (a.id < b.id ? -1 : 1));
    let text = '# Memory\n';
    for (const [kind, heading] of HEADINGS) {
        const under = sorted.filter(each => (each.kind ?? null) === kind);
        if (under.length > 0)
            text += `\n## ${heading}\n\n`;
        for (const { id, content } of under)
            text += `- ${trim(content).split('\n').join('\n  ')} <!-- m:${id} -->\n`;
    }
    return text;
}
/** What's changed by any change to a memory of the owner's, one more or one fewer. */
const versionOf = kept => createHash('sha256').update(JSON.stringify(kept.filter(({ id }) => id.startsWith('user/')).sort((a, b) => a.id < b.id ? -1 : 1))).digest('hex');
/** Why a save isn't made. */
class NotSaved extends Error {
    constructor(bullet, reason) { super(reason); this.bullet = bullet; }
}
/** The bullets of a saved file, as `parse` and `blank` read them: each one's words, the kind it's under (undefined under no heading), and the memory it names. */
export function parse(text) {
    const bullets = [];
    let kind, open = null;
    const finish = () => {
        if (open === null)
            return;
        const said = trim(open.lines.join('\n'));
        const at = said.endsWith(' -->') ? said.lastIndexOf('<!-- m:') : -1;
        const named = at < 0 ? '' : said.slice(at + '<!-- m:'.length, -' -->'.length);
        const id = /^user\/[\w-]+$/u.test(named) ? named : null;
        if (said !== '')
            bullets.push({ number: bullets.length + 1, kind: open.kind, words: id === null ? said : trim(said.slice(0, at)), id });
        open = null;
    };
    for (const line of text.split('\n')) {
        if (line.startsWith('## ')) {
            finish();
            const named = HEADINGS.find(([, heading]) => heading === trim(line.slice(3)));
            if (named === undefined)
                throw new NotSaved(0, `“${trim(line.slice(3))}” isn't one of the headings`);
            [kind] = named;
        }
        else if (line === '#' || line.startsWith('# '))
            finish();
        else if (/^[-*](?: |$)/u.test(line)) {
            finish();
            open = { kind, lines: [line.slice(2)] };
        }
        else if (trim(line) === '') {
            if (open?.lines.some(said => said.includes('<!-- m:')))
                finish();
            open?.lines.push(line.startsWith('  ') ? line.slice(2) : '');
        }
        else if (line.startsWith('  ') && open !== null)
            open.lines.push(line.slice(2));
        else
            throw new NotSaved(0, `“${trim(line)}” isn't a memory or a heading`);
    }
    finish();
    return bullets;
}
/** What a save of `bullets` does to what's `kept`, in the order it's done. */
function plan(bullets, kept) {
    const [moves, keeps, said, named] = [[], [], new Map(), new Map()];
    for (const { number, words } of bullets) {
        if (said.has(words))
            throw new NotSaved(number, `it says the same as bullet ${said.get(words)}: remove one of them`);
        said.set(words, number);
    }
    for (const { number, words, kind, id } of bullets) {
        const was = kept.find(each => each.id === id);
        if (id !== null && named.has(id))
            throw new NotSaved(number, `it names the same memory as bullet ${named.get(id)}`);
        if (id !== null && was === undefined)
            throw new NotSaved(number, 'it names a memory that isn\'t kept: take the part in <!-- --> off it to keep it as a new one');
        named.set(id, number);
        const isSame = was !== undefined && trim(was.content) === words;
        if (isSame && (was.kind ?? null) === kind)
            continue;
        if (kind === undefined)
            throw new NotSaved(number, 'put it under one of the headings');
        (isSame ? moves : keeps).push({ does: isSame ? 'move' : was === undefined ? 'keep' : 'correct', id, words, kind });
    }
    return [...kept.filter(({ id }) => id.startsWith('user/') && !named.has(id)).map(({ id }) => ({ does: 'forget', id })), ...moves, ...keeps];
}
const answer = outcome => ({ kind: 'answered', result: { result: 'memory', outcome } });
const framed = outcome => Buffer.byteLength(JSON.stringify({ type: 'action_result', request_id: 'live-memory-1', result: { result: 'memory', outcome } }));
/** A connection to a broker that keeps `kept`. `onPage` is told the number of each page asked for before it's made, and may change what's kept, or give another answer. A confirmed save makes its first `makes` changes, and then can't write the next: half of it, when it's a correction and `halves`, which leaves the old one and the new. */
export class MemoryBroker {
    sent = [];
    frames = [];
    pages = 0;
    makes = Infinity;
    halves = false;
    serial = 0;
    constructor(kept, { unread = 0, onPage = () => undefined } = {}) { Object.assign(this, { kept, unread, onPage }); }
    subscribe() { return () => { }; }
    connection() { return { kind: 'ready', detail: '' }; }
    #sends(outcome) {
        const bytes = framed(outcome);
        if (bytes > FRAME)
            return { kind: 'unknown', detail: 'Hatchling’s answer was too long to send here.', tooLong: true };
        this.frames.push(bytes);
        return answer(outcome);
    }
    #list(after) {
        const sorted = [...this.kept].sort((a, b) => b.kept_at - a.kept_at || (a.id < b.id ? -1 : 1));
        const [at, id] = after === undefined ? [] : [Number(after.slice(0, after.indexOf('/'))), after.slice(after.indexOf('/') + 1)];
        const rest = after === undefined ? sorted : sorted.filter(each => each.kept_at < at || (each.kept_at === at && each.id > id));
        const page = [];
        let bytes = 0;
        for (const each of rest) {
            bytes += Buffer.byteLength(JSON.stringify(each)) + 1;
            if (bytes > PAGE && page.length > 0)
                return { result: 'listed', kept: page, next: `${page.at(-1).kept_at}/${page.at(-1).id}` };
            page.push(each);
        }
        return { result: 'listed', kept: page, next: null };
    }
    /** Keeps `content` as a memory of `kind`, the newest. */
    keep(content, kind = 'owner') {
        const serial = ++this.serial;
        this.kept = [...this.kept, { id: `user/new-${serial}`, content, kept_at: 1893707200 + serial, approved: true, from: { from: 'chat', chat: 'local' }, ...(kind === null ? {} : { kind }) }];
    }
    forget(id) { this.kept = this.kept.filter(each => each.id !== id); }
    #since() { return { result: 'changed_since', text: render(this.kept), version: versionOf(this.kept) }; }
    #save({ text, version, confirm }) {
        if (Buffer.byteLength(text) > PAGE)
            return { result: 'not_saved', bullet: 0, reason: 'it\'s over 48 KiB: Hatchling saves a memory file up to that size' };
        if (version !== versionOf(this.kept))
            return this.#since();
        let changes;
        try {
            changes = plan(parse(text), this.kept);
        }
        catch (error) {
            if (!(error instanceof NotSaved))
                throw error;
            return { result: 'not_saved', bullet: error.bullet, reason: error.message };
        }
        const count = (...kinds) => changes.filter(({ does }) => kinds.includes(does)).length;
        const counts = { kept: count('keep'), changed: count('correct', 'move'), forgotten: count('forget') };
        if (!confirm)
            return { result: 'would_save', ...counts };
        const next = changes[this.makes];
        for (const { does, id, words, kind } of changes.slice(0, this.makes)) {
            if (does === 'move')
                this.kept = this.kept.map(each => each.id === id ? { ...each, kind } : each);
            else if (id !== null)
                this.forget(id);
            if (does === 'keep' || does === 'correct')
                this.keep(words, kind);
        }
        if (this.halves && next?.does === 'correct')
            this.keep(next.words, next.kind);
        if (next !== undefined)
            return versionOf(this.kept) === version ? { result: 'failed' } : this.#since();
        return { result: 'saved', ...counts, text: render(this.kept), version: versionOf(this.kept) };
    }
    async request(id, action) {
        this.sent.push(action);
        const { op } = action;
        if (op.op === 'document')
            return this.#sends({ result: 'document', text: render(this.kept), version: versionOf(this.kept) });
        if (op.op === 'save_document')
            return this.#sends(this.#save(op));
        if (op.op !== 'list')
            return answer({ result: 'failed' });
        const other = this.onPage(++this.pages, this);
        if (other !== undefined)
            return other;
        const listed = this.#list(op.after);
        return this.#sends(op.after === undefined && this.unread > 0 ? { ...listed, unread: this.unread } : listed);
    }
}
/** The memory `at`, of `bytes` bytes, no other like it, kept as the `at`th. */
export const note = (at, bytes) => ({ id: `user/kept-${String(at).padStart(64, '0')}`, content: `Note ${String(at).padStart(4, '0')} ${'about the garden '.repeat(70)}`.slice(0, bytes - 1).trimEnd().padEnd(bytes, '.'), kept_at: 1793707200 + at, approved: true, from: { from: 'chat', chat: 'local' }, kind: 'owner' });
