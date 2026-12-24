import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { YOUR_SECURITY } from '../../dist/app/features/settings/your-security-text.js';
import { onThisInstall, roomsOnThisInstall, unreadOnThisInstall } from '../../dist/app/features/settings/security.js';
const page = readFileSync(new URL('../../../docs/your-security.md', import.meta.url), 'utf8');
const REPO = 'https://github.com/undergroundrap/hatchling/blob/main';
/** The docs page as the app shows it: no title, the dialog has one, and links that work from there. */
function asShown(text) {
    return text.replace(/^# Your security\n\n/u, '')
        .replace(/\]\(\.\.\/([^)]+)\)/gu, `](${REPO}/$1)`)
        .replace(/\]\(#([^)]+)\)/gu, `](${REPO}/docs/your-security.md#$1)`)
        .replace(/\]\((?!https:)([^)]+)\)/gu, `](${REPO}/docs/$1)`)
        .trimEnd();
}
test('the app shows the docs page, word for word', () => {
    assert.equal(YOUR_SECURITY, asShown(page), 'run `cargo run -p hatchling-dev -- your-security --write`');
});
test('the page never says antivirus, and its limits are the same size as its claims', () => {
    assert.doesNotMatch(page, /antivirus/iu);
    assert.ok(page.includes('## Who does what') && page.includes('## What it can\'t do'));
});
test('the page says only what is true of this install', () => {
    const read = (tier) => ({ kind: 'read', setup: { tier, keys: 0, codes: 0, codesUnconfirmed: false, lastBackup: null, windowsSetup: false } });
    const keyed = more => { const { setup } = read('hardware_key'); return onThisInstall({ kind: 'read', setup: { ...setup, keys: 2, codes: 8, ...more } }); };
    assert.equal(keyed({}), 'On this install, 2 security keys open your vault, with 8 backup codes to fall back on.');
    assert.equal(keyed({ keys: 1, codes: 0 }), 'On this install, 1 security key opens your vault, and no backup codes are left.');
    assert.match(keyed({ codesUnconfirmed: true }), /backup codes were never confirmed saved\.$/u);
    assert.equal(onThisInstall(read('totp')), 'On this install, a code from your authenticator app opens your vault, and no backup codes are left. What makes the app’s codes is on the same disk, so a stolen disk still opens it.');
    assert.match(onThisInstall(read('file')), /same disk.*Protect your vault/u);
    assert.doesNotMatch(onThisInstall(read('file')), /security key/u);
    for (const unknown of [undefined, { kind: 'unread' }, { kind: 'failed', detail: 'x' }]) {
        assert.equal(onThisInstall(unknown), null, 'said only of what has been read');
        assert.equal(roomsOnThisInstall(unknown), null, 'said only of what has been read');
    }
    // Rooms held by process limits alone are the weaker way, and said; a cgroup of their own goes without saying.
    const rooms = (processLimitsOnly) => ({ kind: 'read', setup: { ...read('file').setup, processLimitsOnly } });
    assert.match(roomsOnThisInstall(rooms(true)), /process limits alone.*no cgroup to bound a room's memory and CPU.*computer and its browser can't run.*doctor/u);
    assert.equal(roomsOnThisInstall(rooms(false)), null);
    // An install that couldn't be read is said so; one not read yet, or the demo, isn't.
    assert.match(unreadOnThisInstall({ kind: 'failed', detail: 'x' }), /couldn't read how this install is protected.*doctor/u);
    for (const quiet of [undefined, { kind: 'unread' }, read('file')])
        assert.equal(unreadOnThisInstall(quiet), null);
});
