// The MEMORY file made here, from the list, when Hatchling's own is too long
// to come in one answer (#1602). The broker writes the file in `render`, in
// memory_document.rs: the same headings in the same order, the oldest first
// under each, then by id, and only the owner's memories.
// tests/unit/live-memory-long.test.mjs reads that source, so a change there is
// noticed here. It's only ever read: see `MemoryReading`.
import { MEMORY_KINDS, trimmed } from '../../session/memory.js';
import type { Kept } from './protocol/generated.js';
/** The heading of memories with no kind: OTHER in memory_document.rs. */
const OTHER = 'Other';
/** What's `kept` as the MEMORY file, each memory with its reference. */
export function fileOf(kept: readonly Kept[]): string {
    const sorted = kept.filter(({ id }) => id.startsWith('user/')).sort((a, b) => a.kept_at - b.kept_at || (a.id < b.id ? -1 : 1));
    const sections = [
        ...MEMORY_KINDS.map(({ id, label }) => ({ label, under: sorted.filter(({ kind }) => kind === id) })),
        { label: OTHER, under: sorted.filter(({ kind }) => !MEMORY_KINDS.some(({ id }) => id === kind)) },
    ].filter(({ under }) => under.length > 0);
    return `# Memory\n${sections.map(({ label, under }) => `\n## ${label}\n\n${under.map(({ id, content }) => `- ${trimmed(content).replaceAll('\n', '\n  ')} <!-- m:${id} -->\n`).join('')}`).join('')}`;
}
