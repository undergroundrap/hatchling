// A call on the page (WO-049): the browser's own microphone and loudspeaker,
// the capture that runs beside the page, the note on every page while the
// microphone is open, and where the keyboard goes as its buttons go. Over
// stand-ins for the browser's audio and DOM.
import test, { mock } from 'node:test';
import assert from 'node:assert/strict';
class FakeNode {
    childNodes = [];
    append(...nodes) { this.childNodes.push(...nodes); }
}
class FakeText extends FakeNode {
    constructor(data) { super(); this.data = data; }
}
class FakeElement extends FakeNode {
    attributes = new Map();
    listeners = new Map();
    constructor(tag) { super(); this.tagName = tag; }
    setAttribute(name, value) { this.attributes.set(name, value); }
    addEventListener(name, handler) { this.listeners.set(name, handler); }
    press() { this.listeners.get('click')(); }
    get id() { return this.attributes.get('id') ?? ''; }
    get dataset() { return { focusNext: this.attributes.get('data-focus-next') }; }
    get all() { return [this, ...this.childNodes.filter(child => child instanceof FakeElement).flatMap(child => child.all)]; }
    contains(node) { return this.all.includes(node); }
    querySelectorAll() { return []; }
    replaceChildren(...nodes) { this.childNodes = nodes; }
    focus() { globalThis.document.activeElement = this; }
    style = {};
    isConnected = true;
    animate() { return { playState: 'idle', play() { }, cancel() { } }; }
}
const root = new FakeElement('main');
globalThis.Node = FakeNode;
globalThis.HTMLElement = FakeElement;
globalThis.HTMLInputElement = class {
};
globalThis.HTMLTextAreaElement = class {
};
globalThis.innerWidth = 390;
globalThis.matchMedia = () => ({ matches: true, addEventListener() { }, removeEventListener() { } });
globalThis.document = { activeElement: null, hidden: false, body: { classList: { contains: () => false } }, addEventListener() { }, removeEventListener() { }, createElement: tag => new FakeElement(tag), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data), getElementById: id => root.all.find(node => node.id === id) ?? null, querySelector: () => null };
/** What the page asked of the browser's audio. */
let audio;
class FakeTrack {
    stopped = 0;
    stop() { this.stopped++; }
    addEventListener(name, handler) { assert.equal(name, 'ended'); this.ended = handler; }
}
/** Gives a tone of `audio.loud`, as long as it's asked. */
class FakeMeter {
    read = 0;
    fed = false;
    getFloatTimeDomainData(samples) { this.read++; samples.forEach((_, at) => { samples[at] = audio.loud * (at % 2 ? 1 : -1); }); }
}
class FakeContext {
    state = 'running';
    currentTime = 0;
    resumed = 0;
    closed = false;
    destination = {};
    audioWorklet = { addModule: async (url) => { assert.equal(url, './call-capture.js'); await audio.module; } };
    constructor(options) { this.options = options; audio.contexts.push(this); }
    async resume() { this.resumed++; }
    async close() { this.closed = true; }
    createBuffer(channels, length, rate) { const samples = new Float32Array(length); return { duration: length / rate, getChannelData: () => samples }; }
    createBufferSource() {
        const source = { to: [], connect(node) { source.to.push(node); }, start: from => { source.from = from; }, stop: () => { source.stopped = true; } };
        audio.sources.push(source);
        return source;
    }
    createMediaStreamSource(stream) {
        if (audio.unfit)
            throw new Error('another rate');
        assert.equal(stream, audio.stream);
        return { connect: node => {
                if (node instanceof FakeMeter)
                    node.fed = true;
                else
                    audio.connected = audio.node = node;
            }, disconnect: () => {
                audio.connected = undefined;
                for (const context of audio.contexts)
                    for (const meter of context.meters)
                        meter.fed = false;
            } };
    }
    meters = [];
    createAnalyser() { const meter = new FakeMeter(); this.meters.push(meter); return meter; }
}
function microphone() {
    const track = new FakeTrack();
    return { track, stream: { getTracks: () => [track], getAudioTracks: () => [track] } };
}
function browser() {
    const { track, stream } = microphone();
    audio = { contexts: [], sources: [], track, stream, module: undefined, ask: async () => stream };
    Object.defineProperty(globalThis, 'navigator', { configurable: true, value: { mediaDevices: { getUserMedia: wanted => { audio.wanted = wanted; return audio.ask(); } } } });
    globalThis.AudioContext = FakeContext;
    globalThis.AudioWorkletNode = class {
        port = {};
    };
    return audio;
}
const { browserSound, loudness } = await import('../../dist/app/components/call-sound.js');
const { callButton, callNote } = await import('../../dist/app/features/chat/call.js');
const { replacePreservingFocus } = await import('../../dist/app/components/dom.js');
/** The sound of a page whose microphone is open. */
async function opened() {
    const made = browser();
    const sound = browserSound();
    const log = [], blank = [];
    assert.equal(await sound.open((samples, isBlank) => { log.push([...samples]); blank.push(isBlank); }, () => log.push('lost')), 'open');
    const [speaks, hears] = made.contexts;
    return { ...made, sound, log, blank, speaks, hears, hear: (samples, at = hears.currentTime) => made.node.port.onmessage({ data: { samples, at } }) };
}
test('the microphone is opened with the app’s own sound taken out of it, and let go of at the end', async () => {
    const { sound, log, speaks, hears, track, hear, wanted } = { ...await opened(), wanted: audio.wanted };
    assert.equal(wanted.audio.echoCancellation, true);
    assert.deepEqual(speaks.options, { sampleRate: 24000 });
    assert.deepEqual([speaks.resumed, hears.resumed], [1, 1]);
    hear(Int16Array.of(1, 2));
    sound.close();
    hear(Int16Array.of(3));
    track.ended();
    assert.deepEqual(log, [[1, 2]]);
    assert.equal(track.stopped, 1);
    assert.deepEqual([speaks.closed, hears.closed], [true, true]);
});
test('the microphone is called what the browser calls it, without the device’s numbers', async () => {
    const { sound } = await opened();
    for (const [label, name] of [['Default - Microphone (Yeti Nano) (b58e:0005)', 'Default - Microphone (Yeti Nano)'], ['Microphone (2nd)', 'Microphone (2nd)'], ['', '']]) {
        audio.track.label = label;
        assert.equal(sound.microphone(), name);
    }
    sound.close();
    assert.equal(sound.microphone(), '', 'none is open');
});
test('a microphone that isn’t given, or comes too late, is none', async () => {
    const refused = new DOMException('no', 'NotAllowedError');
    for (const [why, answer] of [[refused, 'refused'], [new DOMException('no', 'NotFoundError'), 'missing'], [new Error('no'), 'missing']]) {
        browser().ask = async () => { throw why; };
        assert.equal(await browserSound().open(() => undefined, () => undefined), answer);
    }
    for (const late of ['ask', 'module']) {
        const made = browser();
        let go;
        const wait = new Promise(resolve => { go = resolve; });
        if (late === 'ask')
            made.ask = async () => { await wait; return made.stream; };
        else
            made.module = wait;
        const sound = browserSound();
        const open = sound.open(() => undefined, () => undefined);
        await new Promise(resolve => setImmediate(resolve));
        sound.close();
        go();
        assert.equal(await open, 'missing');
        assert.ok(made.track.stopped > 0, late);
        assert.equal(made.connected, undefined);
    }
    browser().module = Promise.reject(new Error('no such file'));
    assert.equal(await browserSound().open(() => undefined, () => undefined), 'missing');
});
test('an answer is played without gaps, and nothing of it once it’s hushed', async () => {
    const { sound, sources, speaks } = await opened();
    speaks.currentTime = 10;
    sound.play(new Int16Array(0));
    assert.equal(sources.length, 0);
    sound.play(Int16Array.from({ length: 2400 }, () => 16384));
    sound.play(new Int16Array(4800));
    assert.ok(Math.abs(sources[0].from - 10.08) < 1e-9);
    assert.ok(Math.abs(sources[1].from - 10.18) < 1e-9);
    assert.equal(sources[0].buffer.getChannelData(0)[0], 0.5);
    // Right after the last, though that's nearly over.
    speaks.currentTime = 10.35;
    sound.play(new Int16Array(240));
    assert.ok(Math.abs(sources[2].from - 10.38) < 1e-9);
    // After a gap it starts afresh.
    speaks.currentTime = 12;
    sound.play(new Int16Array(24000));
    assert.ok(Math.abs(sources[3].from - 12.08) < 1e-9);
    sources[0].onended();
    sound.hush();
    assert.deepEqual(sources.map(source => source.stopped), [undefined, true, true, true]);
    sound.close();
    sound.play(new Int16Array(10));
    sound.hush();
    assert.equal(sources.length, 4);
});
test('an answer is never heard as the owner, however late it plays or what’s heard comes', async () => {
    const { sound, log, blank, speaks, hears, hear } = await opened();
    /** Whether what was recorded `at` is heard, the clocks being at `now`: the loudspeaker's is 90 behind the microphone's. */
    const heard = (at, now = at) => {
        [speaks.currentTime, hears.currentTime] = [now - 90, now];
        log.length = 0;
        hear(Int16Array.of(7, 8), at);
        assert.ok(log.length === 1 && log[0].length === 2);
        assert.equal(blank.at(-1), log[0][0] === 0, 'the app says which silence is its own');
        return log[0][0] === 7;
    };
    assert.equal(heard(100), true);
    // A second of it, from 100.08 to 101.08, and half a second in the room.
    sound.play(new Int16Array(24000));
    for (const [at, now, is] of [[100.1, 100.1, false], [101.5, 101.5, false], [101.7, 101.7, true], [101.5, 104, false], [101.7, 104, true]])
        assert.equal(heard(at, now), is, `${at} at ${now}`);
    // A loudspeaker that plays later than it's given sound.
    speaks.outputLatency = 0.3;
    heard(110);
    sound.play(new Int16Array(24000));
    assert.equal(heard(111.8), false);
    assert.equal(heard(112), true);
    speaks.outputLatency = undefined;
    // One the browser held back plays that much later, too.
    heard(120);
    sound.play(new Int16Array(24000));
    heard(120.5);
    speaks.state = 'suspended';
    const at = speaks.currentTime;
    const recorded = (now, when) => {
        [speaks.currentTime, hears.currentTime] = [when, now];
        log.length = 0;
        hear(Int16Array.of(7));
        return log[0][0] === 7;
    };
    assert.equal(recorded(130, at), true, 'nothing plays');
    speaks.state = 'running';
    assert.equal(recorded(130.1, at + 0.1), false);
    assert.equal(recorded(130.9, at + 0.9), false);
    assert.equal(recorded(131.3, at + 1.3), true);
    // Stopped, the room still carries what was playing, and no more.
    heard(140);
    sound.play(new Int16Array(240000));
    assert.equal(heard(141), false);
    sound.hush();
    assert.equal(heard(141.4), false);
    assert.equal(heard(141.6), true);
    sound.close();
});
test('muted, the microphone is let go of, and it’s asked for again', async () => {
    const made = await opened();
    const { sound, log, track, hear } = made;
    sound.mute();
    assert.equal(track.stopped, 1);
    assert.equal(audio.connected, undefined);
    track.ended();
    hear(Int16Array.of(0));
    assert.deepEqual(log, [[0]], 'silence goes on, and the microphone isn’t lost');
    const second = microphone();
    audio.stream = second.stream;
    audio.ask = async () => second.stream;
    assert.equal(await sound.unmute(), 'open');
    assert.equal(audio.connected, audio.node);
    hear(Int16Array.of(5));
    second.track.ended();
    assert.deepEqual(log, [[0], [5], 'lost']);
    sound.mute();
    audio.ask = async () => { throw new DOMException('no', 'NotAllowedError'); };
    assert.equal(await sound.unmute(), 'refused');
    // One the browser won't take after all isn't left open.
    const unfit = microphone();
    audio.stream = unfit.stream;
    audio.ask = async () => unfit.stream;
    audio.unfit = true;
    assert.equal(await sound.unmute(), 'missing');
    assert.equal(unfit.track.stopped, 1);
    audio.unfit = false;
    // Ended while the owner is being asked: what opens since is let go of.
    const third = microphone();
    audio.stream = third.stream;
    let go;
    audio.ask = () => new Promise(resolve => { go = () => resolve(third.stream); });
    const asked = sound.unmute();
    sound.close();
    go();
    assert.equal(await asked, 'missing');
    // And it's no microphone of the next call's.
    audio.ask = async () => third.stream;
    assert.equal(await sound.open(() => undefined, () => undefined), 'open');
    sound.mute();
    const late = microphone();
    audio.ask = () => new Promise(resolve => { go = () => resolve(late.stream); });
    const before = sound.unmute();
    sound.close();
    audio.ask = async () => third.stream;
    assert.equal(await sound.open(() => undefined, () => undefined), 'open');
    audio.stream = late.stream;
    go();
    assert.equal(await before, 'missing');
    assert.equal(late.track.stopped, 1);
    sound.close();
    third.track.stopped = 1;
    assert.deepEqual([second.track.stopped, third.track.stopped], [1, 1]);
    assert.equal(audio.connected, undefined);
});
test('a microphone that gives nothing is lost, and sound the browser held back is asked for again', async () => {
    mock.timers.enable({ apis: ['setInterval'] });
    try {
        const { sound, log, speaks, hears, track, hear } = await opened();
        hears.state = 'suspended';
        speaks.state = 'interrupted';
        mock.timers.tick(1000);
        assert.deepEqual([speaks.resumed, hears.resumed], [2, 2]);
        hears.state = speaks.state = 'running';
        mock.timers.tick(4000);
        assert.deepEqual([speaks.resumed, hears.resumed], [2, 2]);
        hear(Int16Array.of(1));
        mock.timers.tick(5000);
        assert.deepEqual(log, [[1]]);
        mock.timers.tick(1000);
        assert.deepEqual(log, [[1], 'lost']);
        sound.close();
        mock.timers.tick(60000);
        assert.deepEqual(log, [[1], 'lost'], 'nobody asks any more');
        track.ended();
        assert.equal(log.length, 2);
    }
    finally {
        mock.timers.reset();
    }
    const { sound, log, track } = await opened();
    track.ended();
    assert.deepEqual(log, ['lost']);
    sound.close();
});
test('a page without a microphone to offer offers no call', () => {
    browser();
    Object.defineProperty(globalThis, 'navigator', { configurable: true, value: {} });
    assert.equal(browserSound(), undefined);
    browser();
    delete globalThis.AudioWorkletNode;
    assert.equal(browserSound(), undefined);
});
test('what the microphone gives is made 16,000 samples a second, 1,600 at a time', async () => {
    let Capture;
    globalThis.AudioWorkletProcessor = class {
        port = { postMessage: ({ samples, at }) => { this.pieces.push(samples); this.times.push(at); } };
        pieces = [];
        times = [];
    };
    globalThis.registerProcessor = (name, processor) => { assert.equal(name, 'call-capture'); Capture = processor; };
    globalThis.sampleRate = 48000;
    globalThis.currentTime = 4;
    await import('../../public/call-capture.js');
    for (const rate of [48000, 44100, 16000, 8000]) {
        globalThis.sampleRate = rate;
        const capture = new Capture();
        // A second of a slow wave, 128 at a time as a browser gives it.
        for (let at = 0; at < rate; at += 128)
            capture.process([[Float32Array.from({ length: Math.min(128, rate - at) }, (_, i) => 0.5 * Math.sin(2 * Math.PI * 50 * (at + i) / rate))]]);
        assert.ok(capture.pieces.length === 10 || (capture.pieces.length === 9 && capture.at > 1590), `${rate}: ${capture.pieces.length}`);
        const all = capture.pieces.flatMap(piece => [...piece]);
        assert.ok(all.every((value, at) => Math.abs(value - 0.5 * 32767 * Math.sin(2 * Math.PI * 50 * (at + 0.5 - 8000 / rate) / 16000)) < 600), String(rate));
    }
    globalThis.sampleRate = 48000;
    const loud = new Capture();
    assert.equal(loud.process([[new Float32Array(4800).fill(3)]]), true);
    assert.equal(loud.process([[new Float32Array(4800).fill(-3)]]), true);
    assert.equal(loud.process([[]]), true);
    assert.equal(loud.process([]), true);
    assert.deepEqual(loud.pieces.map(piece => [piece.length, piece[0], piece[1599]]), [[1600, 32767, 32767], [1600, -32767, -32767]]);
    assert.deepEqual(loud.times, [4, 4]);
    // With no microphone it goes on as often, in silence.
    const none = new Capture();
    for (const inputs of [[[]], []])
        for (let i = 0; i < 75; i++)
            assert.equal(none.process(inputs), true);
    assert.equal(none.pieces.length, 4);
    assert.ok(none.pieces.flatMap(piece => [...piece]).every(value => value === 0));
    // What's too high to carry isn't folded down into the voice.
    const high = new Capture();
    high.process([[Float32Array.from({ length: 4800 }, (_, i) => i % 3 === 0 ? 1 : -0.5)]]);
    assert.ok([...high.pieces[0]].every(value => value === 0));
});
test('how loud it is goes by the ear, from silence to a voice’s loudest', () => {
    const tone = loud => loudness(new Float32Array(64).fill(loud));
    assert.deepEqual([tone(0), tone(0.001), tone(0.5), tone(1)], [0, 0, 1, 1]);
    const [soft, more, loud] = [0.005, 0.02, 0.08].map(tone);
    assert.ok(soft > 0 && loud < 1);
    // Four times the wave is as much more, wherever it starts.
    assert.ok(Math.abs((more - soft) - (loud - more)) < 1e-6 && more - soft > 0.2);
});
test('the level is the sound that’s really played, or really heard, and none where there’s none', async () => {
    const { sound, speaks, hears, sources } = await opened();
    audio.loud = 0.05;
    assert.deepEqual([...speaks.meters, ...hears.meters], [], 'nothing is measured until it’s asked');
    assert.equal(sound.level('played'), 0, 'nothing plays');
    assert.equal(speaks.meters.length, 0);
    // A second from 0.08. What was given before it was first asked is measured too.
    sound.play(new Int16Array(24000));
    speaks.currentTime = 0.5;
    const level = sound.level('played');
    assert.ok(level > 0.3 && level < 1);
    assert.deepEqual(sources[0].to, [speaks.destination, speaks.meters[0]]);
    audio.loud = 0;
    assert.equal(sound.level('played'), 0, 'a silence in the answer');
    audio.loud = 0.05;
    sound.play(new Int16Array(24000));
    assert.deepEqual(sources[1].to, [speaks.destination, speaks.meters[0]]);
    speaks.currentTime = 2.2;
    assert.equal(sound.level('played'), 0, 'over, whatever the meter still holds');
    sound.play(new Int16Array(24000));
    speaks.state = 'suspended';
    assert.equal(sound.level('played'), 0, 'the browser holds it back');
    speaks.state = 'running';
    assert.ok(sound.level('played') > 0);
    sound.hush();
    assert.equal(sound.level('played'), 0, 'hushed');
    // The microphone's own.
    assert.ok(sound.level('heard') > 0);
    assert.equal(hears.meters[0].fed, true);
    sound.mute();
    assert.equal(sound.level('heard'), 0, 'muted, it’s let go of');
    assert.equal(hears.meters[0].fed, false);
    await sound.unmute();
    assert.equal(hears.meters[0].fed, true);
    assert.ok(sound.level('heard') > 0);
    assert.deepEqual([speaks.meters.length, hears.meters.length], [1, 1]);
    sound.close();
    const reads = [speaks, hears].map(context => context.meters[0].read);
    assert.deepEqual([sound.level('played'), sound.level('heard')], [0, 0]);
    assert.deepEqual([speaks, hears].map(context => context.meters[0].read), reads, 'the call is over: nothing is measured');
});
test('an answer the room still carries isn’t shown as the owner’s voice', async () => {
    const { sound, speaks, hears, hear } = await opened();
    audio.loud = 0.05;
    sound.play(new Int16Array(24000));
    hear(Int16Array.of(1));
    speaks.currentTime = hears.currentTime = 1.3;
    assert.equal(sound.level('heard'), 0);
    speaks.currentTime = hears.currentTime = 1.7;
    assert.ok(sound.level('heard') > 0);
    sound.close();
});
/** A page in `chat`, over a call that's `view`. */
function page(view, { chat = 'main', connection = 'ready', caughtUp = true, paused = null } = {}) {
    const asked = [];
    const call = { takes: id => id === 'main', current: () => view, start: () => asked.push('start'), mute: muted => asked.push(muted), hush: () => asked.push('hush'), end: () => asked.push('end'), dismiss: () => asked.push('dismiss'), level: () => 0 };
    return { asked, call, ui: { chatId: chat, route: 'library' }, state: { settings: { avatar: '' }, threads: [] }, dock: { isOpen: false }, delivery: { connection: { kind: connection } }, inbox: { caughtUp: () => caughtUp }, setup: { current: () => ({ kind: 'read', setup: { paused } }) } };
}
const on = (fields) => ({ kind: 'on', phase: 'listening', muted: false, unsent: null, ...fields });
const text = (node) => node instanceof FakeText ? node.data : node.childNodes.map(text).join('');
const named = (node, id) => node.all.find(one => one.id === id);
test('the Call button is there when a call can be made, and only then', () => {
    const made = page({ kind: 'none' });
    callButton(made, 'composer').press();
    assert.deepEqual(made.asked, ['start']);
    assert.notEqual(callButton(page({ kind: 'over', detail: 'x', asked: false }), 'composer'), null);
    for (const [view, where] of [[on({}), {}], [{ kind: 'none' }, { chat: 'other' }], [{ kind: 'none' }, { connection: 'offline' }], [{ kind: 'none' }, { caughtUp: false }], [{ kind: 'none' }, { paused: { by: 'owner' } }]])
        assert.equal(callButton(page(view, where), 'composer'), null);
    assert.equal(callButton({ ui: { chatId: 'main' } }, 'composer'), null);
});
test('while the microphone is open every page says so, with the way to mute and end it', () => {
    // A library page is in no chat that takes a call.
    const made = page(on({}), { chat: 'other', connection: 'offline' });
    const note = callNote(made);
    assert.match(text(note), /Listening/u);
    assert.equal(named(note, 'call-hush'), undefined);
    named(note, 'call-mute').press();
    named(note, 'call-end').press();
    assert.deepEqual(made.asked, [true, 'end']);
    const speaking = page(on({ phase: 'speaking', muted: true }));
    const other = callNote(speaking);
    named(other, 'call-hush').press();
    named(other, 'call-mute').press();
    assert.deepEqual(speaking.asked, ['hush', false]);
    assert.match(text(callNote(page(on({ muted: true })))), /muted/u);
    assert.match(text(callNote(page(on({ phase: 'working', muted: true })))), /Working on it\s+You’re muted/u);
    assert.match(text(callNote(page(on({ phase: 'getting_ready' })))), /You can talk already/u);
    assert.match(text(callNote(page(on({ phase: 'getting_ready', muted: true })))), /You’re muted\.$/u);
    const ready = (usual, fields) => {
        const made = page(on({ phase: 'getting_ready', ready: { since: 0, usual }, ...fields })), said = text(callNote(made));
        // Over, so its ring stops filling.
        made.call.current = () => ({ kind: 'none' });
        callNote(made);
        return said;
    };
    assert.match(ready(null), /^Getting ready\. This can take a minute\. You can talk already/u);
    assert.match(ready(18400), /^Getting ready: about 20 seconds, as last time\. You can talk already\.$/u);
    assert.match(ready(900), /about 5 seconds/u);
    assert.match(ready(18400, { muted: true }), /^Getting ready: about 20 seconds, as last time\. You’re muted\.$/u);
    assert.match(text(callNote(page(on({ ready: { since: 0, usual: 18400 } })))), /^Listening/u, 'once it’s ready it says no more of it');
    const quiet = (name, fields) => text(callNote(page(on({ quiet: name, ...fields }))));
    assert.match(quiet('Yeti Nano'), /No voice yet from Yeti Nano\. If that’s the wrong one, choose another/u);
    assert.match(quiet(''), /No voice yet from your microphone\. If/u);
    for (const fields of [{ muted: true }, { phase: 'speaking' }])
        assert.doesNotMatch(quiet('Yeti Nano', fields), /No voice yet/u);
    assert.doesNotMatch(quiet(null), /No voice yet/u);
    const held = page(on({ phase: 'listening' }));
    held.tray = { waits: () => 'secret' };
    assert.match(text(callNote(held)), /hears only silence for now: a file that may hold a secret waits for your word, in the chat\./u);
    held.call.current = () => on({ quiet: 'Yeti Nano' });
    assert.doesNotMatch(text(callNote(held)), /No voice yet/u);
    const beside = { ...held, sideChats: {}, state: { ...held.state, chats: [{ id: 'main' }, { id: 'chat-taxes' }] } };
    assert.match(text(callNote(beside)), /waits for your word, in the main chat\./u, 'which one, as there are others');
    assert.doesNotMatch(text(callNote(held)), /Listening/u);
    held.tray = { waits: () => 'telling' };
    assert.match(text(callNote(held)), /hears only silence for a moment: Hatchling is being told of the file you allowed\./u);
    assert.match(text(callNote(page(on({ unsent: 'delete it' })))), /Not sent.*delete it/u);
    assert.match(text(callNote(page(on({ unsent: '' })))), /couldn’t be made out/u);
    assert.doesNotMatch(text(callNote(page(on({})))), /say it again/u);
    assert.equal(named(callNote(page(on({ phase: 'microphone' }))), 'call-mute'), undefined, 'there is none to let go of yet');
    assert.equal(callNote(page({ kind: 'none' })), null);
    assert.equal(callNote({}), null);
    const over = page({ kind: 'over', detail: 'The call is over.', asked: false });
    const last = callNote(over);
    assert.match(text(last), /is over/u);
    named(last, 'call-dismiss').press();
    assert.deepEqual(over.asked, ['dismiss']);
    // An end the owner asked for is no failure.
    for (const asked of [true, false])
        assert.equal(/failed/u.test(callNote(page({ kind: 'over', detail: 'x', asked })).attributes.get('class')), !asked);
});
test('the keyboard goes on from a button that goes as it’s used', () => {
    const shown = (view) => {
        const made = page(view);
        const content = new FakeElement('div');
        content.setAttribute('id', 'main');
        content.append(...[callNote(made), callButton(made, 'composer')].filter(node => node !== null));
        replacePreservingFocus(root, content);
    };
    const at = () => document.activeElement.id;
    shown({ kind: 'none' });
    named(root, 'call-start').focus();
    for (const [view, id] of [
        [on({ phase: 'microphone' }), 'call-note'],
        [on({ phase: 'speaking' }), 'call-note'],
        [{ kind: 'over', detail: 'x', asked: false }, 'call-note'],
        [{ kind: 'none' }, 'main'],
    ]) {
        shown(view);
        assert.equal(at(), id);
    }
    for (const [id, before, after, next] of [
        ['call-hush', on({ phase: 'speaking' }), on({}), 'call-note'],
        ['call-mute', on({}), on({ muted: true }), 'call-mute'],
        ['call-end', on({}), { kind: 'none' }, 'main'],
        ['call-dismiss', { kind: 'over', detail: 'x', asked: false }, { kind: 'none' }, 'main'],
    ]) {
        shown(before);
        named(root, id).focus();
        shown(after);
        assert.equal(at(), next, id);
    }
});
