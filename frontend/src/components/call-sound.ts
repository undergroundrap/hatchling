// The browser's microphone and loudspeaker, as a call uses them (WO-049). The
// microphone is open only while a call is, and what it hears is kept nowhere.
import type { CallSound, Opened } from '../session/call.js';
/** The rate of an answer read out. */
const SPOKEN_RATE = 24000;
/** How far ahead the first sound of an answer is put, so it doesn't start with a gap. */
const HEADROOM_S = 0.08;
/** How long after the last of an answer the room may still carry it. */
const TAIL_S = 0.5;
/** How often it's looked whether the microphone still gives sound, and how many looks in a row may find none. */
const LOOK_MS = 1000;
const LOOKS = 5;
/** How many of the last samples say how loud it is now: a fiftieth of a second of the microphone's. */
const MEASURED = 1024;
/** What's as good as silence, and what's as loud as a voice gets, in decibels under the loudest there can be. */
const QUIET_DB = -52;
const LOUD_DB = -16;
/** How loud `samples` are, from 0 to 1, as an ear would have it. */
export function loudness(samples: Float32Array): number {
    const power = samples.reduce((sum, sample) => sum + sample * sample, 0) / samples.length;
    return Math.max(0, Math.min(1, (10 * Math.log10(power) - QUIET_DB) / (LOUD_DB - QUIET_DB)));
}
/** Asks for the microphone, with what the browser plays taken out of it. */
async function ask(): Promise<MediaStream | Exclude<Opened, 'open'>> {
    try {
        return await navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true, autoGainControl: true } });
    }
    catch (error) {
        return error instanceof DOMException && error.name === 'NotAllowedError' ? 'refused' : 'missing';
    }
}
function letGo(stream: MediaStream | undefined): void {
    for (const track of stream?.getTracks() ?? [])
        track.stop();
}
class BrowserSound implements CallSound {
    #stream: MediaStream | undefined;
    #source: MediaStreamAudioSourceNode | undefined;
    #capture: AudioWorkletNode | undefined;
    #hears: AudioContext | undefined;
    #speaks: AudioContext | undefined;
    readonly #playing = new Set<AudioBufferSourceNode>();
    /** When what's been given to play is over, on the loudspeaker's clock. */
    #until = 0;
    /** When the room has carried the last of that, on the microphone's clock. */
    #carries = 0;
    /** What says how loud each is, once that's asked. */
    #playedMeter: AnalyserNode | undefined;
    #heardMeter: AnalyserNode | undefined;
    readonly #measured = new Float32Array(MEASURED);
    #looking: ReturnType<typeof setInterval> | undefined;
    /** Told apart from one closed while the owner was being asked. */
    #turn = 0;
    async open(heard: (samples: Int16Array, isBlank: boolean) => void, lost: () => void): Promise<Opened> {
        const turn = ++this.#turn;
        // Made as the owner presses Call: later, a browser may not let it sound.
        const speaks = new AudioContext({ sampleRate: SPOKEN_RATE });
        this.#speaks = speaks;
        this.#until = 0;
        this.#carries = 0;
        void speaks.resume();
        const stream = await ask();
        if (typeof stream === 'string')
            return stream;
        if (turn !== this.#turn) {
            letGo(stream);
            return 'missing';
        }
        this.#stream = stream;
        try {
            const hears = new AudioContext();
            this.#hears = hears;
            void hears.resume();
            await hears.audioWorklet.addModule('./call-capture.js');
            if (turn !== this.#turn)
                return 'missing';
            const capture = new AudioWorkletNode(hears, 'call-capture', { numberOfOutputs: 0 });
            this.#capture = capture;
            // Counted in looks and not by the clock, so a computer that slept isn't a microphone that stopped.
            let without = 0;
            capture.port.onmessage = (event: MessageEvent<{
                samples: Int16Array;
                at: number;
            }>) => {
                without = 0;
                if (turn !== this.#turn)
                    return;
                const { samples, at } = event.data;
                this.#mark();
                // An answer is never heard as the owner, however late it plays or this comes.
                const isBlank = at < this.#carries;
                heard(isBlank ? new Int16Array(samples.length) : samples, isBlank);
            };
            this.#plug(hears, capture, stream, lost);
            // A browser may hold sound back, as a phone does for a call of its own: it's asked for again.
            this.#looking = setInterval(() => {
                for (const context of [hears, speaks])
                    if (context.state !== 'running')
                        void context.resume();
                if (++without > LOOKS)
                    lost();
            }, LOOK_MS);
            this.#lost = lost;
        }
        catch {
            return 'missing';
        }
        return 'open';
    }
    #lost: () => void = () => undefined;
    #plug(hears: AudioContext, capture: AudioWorkletNode, stream: MediaStream, lost: () => void): void {
        this.#stream = stream;
        this.#source = hears.createMediaStreamSource(stream);
        this.#source.connect(capture);
        if (this.#heardMeter !== undefined)
            this.#source.connect(this.#heardMeter);
        stream.getAudioTracks()[0]?.addEventListener('ended', () => {
            if (stream === this.#stream)
                lost();
        });
    }
    mute(): void {
        this.#source?.disconnect();
        this.#source = undefined;
        letGo(this.#stream);
        this.#stream = undefined;
    }
    async unmute(): Promise<Opened> {
        const turn = this.#turn;
        const stream = await ask();
        if (typeof stream === 'string')
            return stream;
        const [hears, capture] = [this.#hears, this.#capture];
        if (turn !== this.#turn || hears === undefined || capture === undefined) {
            letGo(stream);
            return 'missing';
        }
        try {
            this.#plug(hears, capture, stream, this.#lost);
        }
        catch {
            // As where a browser won't take it at the call's rate: it isn't left open behind a page that says it's muted.
            this.mute();
            return 'missing';
        }
        return 'open';
    }
    /** Keeps when the last of what's been given to play will have been carried, going by both clocks now. */
    #mark(): void {
        const [speaks, hears] = [this.#speaks, this.#hears];
        if (speaks?.state !== 'running' || hears === undefined || this.#until === 0)
            return;
        this.#carries = Math.max(this.#carries, hears.currentTime + this.#until - speaks.currentTime + (speaks.outputLatency ?? 0) + TAIL_S);
    }
    play(samples: Int16Array): void {
        const speaks = this.#speaks;
        if (speaks === undefined || samples.length === 0)
            return;
        const buffer = speaks.createBuffer(1, samples.length, SPOKEN_RATE);
        buffer.getChannelData(0).set(Float32Array.from(samples, sample => sample / 32768));
        const source = speaks.createBufferSource();
        source.buffer = buffer;
        source.connect(speaks.destination);
        if (this.#playedMeter !== undefined)
            source.connect(this.#playedMeter);
        this.#playing.add(source);
        source.onended = () => { this.#playing.delete(source); };
        const from = Math.max(this.#until, speaks.currentTime + (this.#until > speaks.currentTime ? 0 : HEADROOM_S));
        source.start(from);
        this.#until = from + buffer.duration;
    }
    hush(): void {
        for (const source of this.#playing)
            source.stop();
        this.#playing.clear();
        // The room still carries what was playing, and nothing after it: that's looked at again with the next sound.
        this.#until = Math.min(this.#until, this.#speaks?.currentTime ?? 0);
        this.#carries = 0;
    }
    level(of: 'played' | 'heard'): number {
        const context = of === 'played' ? this.#speaks : this.#hears;
        // A meter keeps the last it was given, so it's asked only while there's more.
        if (context?.state !== 'running' || (of === 'played' ? context.currentTime >= this.#until : this.#source === undefined || context.currentTime < this.#carries))
            return 0;
        const meter = (of === 'played' ? this.#playedMeter : this.#heardMeter) ?? this.#measure(of, context);
        meter.getFloatTimeDomainData(this.#measured);
        return loudness(this.#measured);
    }
    #measure(of: 'played' | 'heard', context: AudioContext): AnalyserNode {
        const meter = context.createAnalyser();
        meter.fftSize = MEASURED;
        if (of === 'played') {
            this.#playedMeter = meter;
            for (const source of this.#playing)
                source.connect(meter);
        }
        else {
            this.#heardMeter = meter;
            this.#source?.connect(meter);
        }
        return meter;
    }
    microphone(): string {
        // Some browsers put the device's numbers after its name.
        return (this.#stream?.getAudioTracks()[0]?.label ?? '').replace(/ \([\da-f]{4}:[\da-f]{4}\)$/u, '');
    }
    close(): void {
        this.#turn++;
        clearInterval(this.#looking);
        this.hush();
        this.mute();
        void this.#hears?.close();
        void this.#speaks?.close();
        this.#capture = undefined;
        this.#playedMeter = undefined;
        this.#heardMeter = undefined;
        this.#hears = undefined;
        this.#speaks = undefined;
    }
}
/** The microphone and loudspeaker, where the browser gives a page any: over HTTPS, or on this computer. */
export function browserSound(): CallSound | undefined {
    return navigator.mediaDevices === undefined || typeof AudioWorkletNode === 'undefined' ? undefined : new BrowserSound();
}
