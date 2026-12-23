// Where a chat is left: only its owner moves it, whatever size its box is given.
import test from 'node:test';
import assert from 'node:assert/strict';
import { ChatPlaces } from '../../dist/app/app/chat-place.js';
/** A box that scrolls as a browser's does: never past its end, and put back there by itself when there's less of it. */
class Box {
    #top = 0;
    clientWidth = 800;
    constructor(scrollHeight = 1000, clientHeight = 400) { Object.assign(this, { scrollHeight, clientHeight }); }
    get end() { return Math.max(0, this.scrollHeight - this.clientHeight); }
    get scrollTop() { return this.#top; }
    set scrollTop(top) { this.#top = Math.min(Math.max(0, top), this.end); }
    get left() { return this.end - this.#top; }
    /** It has no words to hold on to: chat-words.test.mjs has those. */
    first() { return null; }
    /** The looks in it, by id: 'reading', 'shown', or none for one with nothing to show. */
    looks = {};
    look(id) { return this.looks[id] ?? null; }
    size(size) { Object.assign(this, size); this.scrollTop = this.#top; return this; }
}
/** A chat its owner left `up` above its end. */
function left(up) {
    const [places, box] = [new ChatPlaces(), new Box()];
    assert.equal(places.draw('one', box, 'said'), true);
    assert.equal(box.left, 0);
    box.scrollTop -= up;
    assert.equal(places.look('one', box), up < 60);
    return { places, box, look: () => places.look('one', box) };
}
/** The same chat drawn anew: another box. */
function drawn(places, box, size = {}, said = 'said') {
    const next = new Box(size.scrollHeight ?? box.scrollHeight, size.clientHeight ?? box.clientHeight);
    next.clientWidth = size.clientWidth ?? box.clientWidth;
    return { box: next, near: places.draw('one', next, said) };
}
test('a chat starts at its end, and goes on with each new word', () => {
    const { places, box } = left(0);
    assert.equal(drawn(places, box, { scrollHeight: 1300 }).box.left, 0);
});
test('one at its end is kept there by every size', () => {
    const { box, look } = left(0);
    for (const size of [{ clientHeight: 250 }, { clientHeight: 500 }, { scrollHeight: 1100 }, { scrollHeight: 1400, clientWidth: 500 }, { scrollHeight: 900, clientWidth: 900 }]) {
        box.size(size);
        assert.equal(look(), true);
        assert.equal(box.left, 0);
    }
});
test('one just drawn is, too, before anybody has looked at it', () => {
    const [places, box] = [new ChatPlaces(), new Box()];
    places.draw('one', box, 'said');
    box.size({ clientHeight: 250 });
    assert.equal(places.look('one', box), true);
    assert.equal(box.left, 0);
});
test('who is shown its end by a taller window is taken along, and is at it from then on', () => {
    const { places, box, look } = left(100);
    box.size({ clientHeight: 500 });
    look();
    assert.equal(places.sight('one').isAtEnd, false);
    assert.equal(drawn(places, box, { scrollHeight: 1200 }, 'more said').box.left, 0);
    assert.equal(places.sight('one').isAtEnd, true);
});
test('up to 60 above its end new words take it along, and from there on they do not', () => {
    for (const [up, taken] of [[1, true], [59, true], [60, false], [300, false]]) {
        const { places, box } = left(up);
        // Taken along, they are at its end, however much is said while they're elsewhere: it's drawn from there.
        assert.equal(places.sight('one').isAtEnd, taken);
        const after = drawn(places, box, { scrollHeight: 1200 });
        assert.equal(after.box.left, taken ? 0 : up + 200);
        assert.equal(after.near, taken);
    }
});
test('one drawn anew with nothing new stays where it was left', () => {
    for (const up of [30, 300]) {
        const { places, box } = left(up);
        assert.equal(drawn(places, box).box.left, up);
    }
});
test('the same words at another width are not new ones', () => {
    const { places, box } = left(30);
    const narrow = drawn(places, box, { scrollHeight: 1200, clientWidth: 500 });
    assert.equal(narrow.box.scrollTop, box.scrollTop);
    assert.equal(narrow.near, true);
    assert.equal(drawn(places, narrow.box, { scrollHeight: 1300 }).box.left, 0);
});
test('and new ones at another width take along who was near, and nobody else', () => {
    for (const [up, taken] of [[30, true], [300, false]]) {
        const { places, box } = left(up);
        const { box: narrow, near } = drawn(places, box, { scrollHeight: 1500, clientWidth: 500 }, 'more said');
        assert.deepEqual([narrow.left, near], [taken ? 0 : up + 500, taken]);
        // Said once, they are not new again.
        narrow.scrollTop = narrow.end - 30;
        places.look('one', narrow);
        assert.equal(drawn(places, narrow, { scrollHeight: 1900, clientWidth: 400 }, 'more said').box.left, 430);
    }
});
test('another size may round its place to the pixels of the screen', () => {
    for (const up of [0, 30, 300]) {
        const { box, look } = left(up);
        const near = up < 60;
        box.size({ clientHeight: 360 });
        box.scrollTop += 0.09;
        assert.equal(look(), near);
        assert.equal(box.left, up === 0 ? 0 : up + 40);
        // With no other size the owner may move it by as little.
        box.scrollTop -= 0.5;
        look();
        box.size({ clientHeight: 350 });
        look();
        assert.equal(box.left, up === 0 ? 0 : up + 50.5);
    }
});
test('who was left higher up and is shown the end is taken along by new words', () => {
    const { places, box, look } = left(300);
    box.size({ scrollHeight: 600, clientWidth: 1200 });
    look();
    const more = drawn(places, box, { scrollHeight: 700 }, 'more said').box;
    assert.equal(more.left, 0);
    assert.equal(drawn(places, more, { scrollHeight: 1500 }, 'and more').box.left, 0);
});
test('who was near its end still is with less of it in sight, however often it is looked at', () => {
    const { places, box, look } = left(30);
    box.size({ clientHeight: 300 });
    for (let turn = 0; turn < 3; turn++)
        assert.equal(look(), true);
    assert.equal(box.left, 130);
    const again = drawn(places, box);
    assert.deepEqual([again.box.left, again.near], [130, true]);
    assert.equal(places.look('one', again.box), true);
    assert.equal(drawn(places, again.box, { scrollHeight: 1050 }).box.left, 0);
});
test('a size that puts a chat at its end for a while does not keep it there', () => {
    const { places, box, look } = left(300);
    const top = box.scrollTop;
    box.size({ scrollHeight: 600, clientWidth: 1200 });
    assert.equal(box.left, 0);
    // At its end for now: nothing to jump to.
    assert.equal(look(), true);
    const wide = drawn(places, box);
    assert.equal(wide.box.left, 0);
    wide.box.size({ scrollHeight: 1000, clientWidth: 800 });
    assert.equal(places.look('one', wide.box), false);
    assert.equal(wide.box.scrollTop, top);
    assert.equal(drawn(places, wide.box).box.scrollTop, top);
});
test('the owner moves it while its size changes too', () => {
    const { places, box, look } = left(0);
    box.size({ clientHeight: 380 });
    box.scrollTop -= 100;
    assert.equal(look(), false);
    assert.equal(box.left, 120);
    // To its end, with more to scroll than there was.
    box.size({ clientHeight: 300 });
    box.scrollTop = box.end;
    assert.equal(look(), true);
    box.size({ clientHeight: 200 });
    look();
    assert.equal(box.left, 0);
});
test('on its way to its end as the owner asked, it gets there, drawn anew or not', () => {
    const { places, box, look } = left(300);
    places.go('one');
    box.scrollTop += 100;
    look();
    assert.equal(drawn(places, box).box.left, 0);
    places.go('never seen');
});
test('and the owner can turn round on the way', () => {
    const { places, box, look } = left(300);
    places.go('one');
    box.scrollTop += 100;
    look();
    box.scrollTop -= 40;
    assert.equal(look(), false);
    box.scrollTop += 10;
    assert.equal(look(), false);
    assert.equal(drawn(places, box, { scrollHeight: 1200 }).box.left, 430);
});
test('each chat has a place of its own, and one never drawn is where it is', () => {
    const { places, box } = left(300);
    const other = new Box(2000);
    assert.equal(places.look('two', other), false);
    other.scrollTop = 1590;
    assert.equal(places.look('two', other), true);
    assert.equal(drawn(places, box).box.left, 300);
});
/** The same chat drawn anew with `looks` in it. */
function drawnWith(places, box, looks, size = {}, said = 'said') {
    const next = new Box(size.scrollHeight ?? box.scrollHeight, size.clientHeight ?? box.clientHeight);
    next.looks = looks;
    return { box: next, near: places.draw('one', next, said) };
}
test('a look that shows text doesn\'t take the owner to the end, however it grows, and closed it goes on as before', () => {
    for (const up of [0, 30, 300]) {
        const { places, box } = left(up);
        places.stay('one', box, 'a');
        const reading = drawnWith(places, box, { a: 'reading' }, { scrollHeight: 1020 });
        assert.equal(reading.box.scrollTop, box.scrollTop);
        // Near its end or not, what they read in it is in sight, and stays drawn.
        assert.equal(places.sight('one').isAtEnd, false);
        const open = drawnWith(places, reading.box, { a: 'shown' }, { scrollHeight: 1300 });
        assert.deepEqual([open.box.scrollTop, open.near], [box.scrollTop, false]);
        // Looked at with nothing moved, and with words that come meanwhile, it stays.
        places.look('one', open.box);
        const more = drawnWith(places, open.box, { a: 'shown' }, { scrollHeight: 1400 }, 'more said');
        assert.equal(more.box.scrollTop, box.scrollTop);
        places.stay('one', more.box, 'a');
        const closed = drawn(places, more.box, { scrollHeight: 1100 }, 'more said');
        assert.equal(closed.box.scrollTop, box.scrollTop);
        assert.equal(drawn(places, closed.box, { scrollHeight: 1200 }, 'and more').box.left, up + 200);
    }
});
test('closed where that leaves it at its end, new words take it along again; so does the owner\'s own scrolling there', () => {
    const { places, box } = left(0);
    places.stay('one', box, 'a');
    const open = drawnWith(places, box, { a: 'shown' }, { scrollHeight: 1300 }).box;
    places.stay('one', open, 'a');
    const closed = drawn(places, open, { scrollHeight: 1000 });
    assert.deepEqual([closed.box.left, closed.near], [0, true]);
    assert.equal(drawn(places, closed.box, { scrollHeight: 1200 }, 'more said').box.left, 0);
    places.stay('one', closed.box, 'a');
    const again = drawnWith(places, closed.box, { a: 'shown' }, { scrollHeight: 1500 }).box;
    again.scrollTop = again.end;
    places.look('one', again);
    assert.equal(drawnWith(places, again, { a: 'shown' }, { scrollHeight: 1700 }, 'and more').box.left, 0);
});
test('a look with nothing to show lets go, and who was near the end is there for what comes, or came while it was read', () => {
    for (const [up, taken] of [[0, true], [30, true], [300, false]])
        for (const came of [false, true]) {
            const { places, box } = left(up);
            places.stay('one', box, 'a');
            let next = drawnWith(places, box, { a: 'reading' }, { scrollHeight: 1020 }).box;
            if (came)
                next = drawnWith(places, next, { a: 'reading' }, { scrollHeight: 1220 }, 'came').box;
            assert.equal(next.scrollTop, box.scrollTop, 'held while it is read');
            const failed = drawn(places, next, { scrollHeight: next.scrollHeight + 90 }, came ? 'came' : 'said').box;
            assert.equal(failed.left === 0, taken);
            assert.equal(drawn(places, failed, { scrollHeight: failed.scrollHeight + 500 }, 'more said').box.left === 0, taken);
        }
});
test('a look that goes with its file lets go where the owner is', () => {
    const { places, box } = left(0);
    places.stay('one', box, 'a');
    const open = drawnWith(places, box, { a: 'shown' }, { scrollHeight: 1400 }).box;
    const gone = drawn(places, open, { scrollHeight: 980 });
    assert.deepEqual([gone.box.left, gone.near], [0, true]);
    assert.equal(drawn(places, gone.box, { scrollHeight: 1300 }, 'more said').box.left, 0);
});
test('a second look that fails doesn\'t let go of one that is read', () => {
    const { places, box } = left(0);
    places.stay('one', box, 'a');
    const open = drawnWith(places, box, { a: 'shown' }, { scrollHeight: 1300 }).box;
    places.stay('one', open, 'b');
    const failed = drawnWith(places, open, { a: 'shown' }, { scrollHeight: 1320 }).box;
    assert.equal(failed.scrollTop, box.scrollTop);
    assert.equal(drawnWith(places, failed, { a: 'shown' }, { scrollHeight: 1600 }, 'more said').box.scrollTop, box.scrollTop);
});
test('what the owner says takes the chat to its end from then on, a look open or not, in a chat shorter than its box too', () => {
    for (const [height, opened] of [[250, 270], [400, 400], [1000, 1300]])
        for (const looks of [{}, { a: 'shown' }]) {
            const places = new ChatPlaces();
            let box = new Box(height);
            places.draw('one', box, '0');
            places.stay('one', box, 'a');
            box = drawnWith(places, box, { a: 'shown' }, { scrollHeight: opened }, '0').box;
            if (!looks.a) {
                places.stay('one', box, 'a');
                box = drawn(places, box, { scrollHeight: height }, '0').box;
            }
            places.end('one');
            for (let words = 1; words <= 4; words++) {
                box = drawnWith(places, box, looks, { scrollHeight: opened + words * 150 }, String(words)).box;
                assert.equal(places.look('one', box), true);
                assert.equal(box.left, 0, `${height} high, ${words} said`);
            }
        }
    // A chat never drawn has no place to take it to.
    new ChatPlaces().end('one');
});
