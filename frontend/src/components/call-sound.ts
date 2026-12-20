// The browser's microphone and loudspeaker, as a call uses them (WO-049). The
// microphone is open only while a call is, and what it hears is kept nowhere.
import type { CallSound } from '../session/call.js';
/** The rate of an answer read out. */
const SPOKEN_RATE = 24000;
/** How far ahead the first sound of an answer is put, so it doesn't start with a gap. */
const HEADROOM_S = 0.08;
/** How long after the last of an answer the room may still carry it. */
const TAIL_S = 0.5;
/** How often it's looked whether the microphone still gives sound, and how many looks in a row may find none. */
const LOOK_MS = 1000;
const LOOKS = 5;
class BrowserSound implements CallSound {
    #stream: MediaStream | undefined;
    #hears: AudioContext | undefined;
    #speaks: AudioContext | undefined;
    readonly #playing = new Set<AudioBufferSourceNode>();
    /** When what's been given to play is over, on the loudspeaker's clock. */
    #until = 0;
    #looking: ReturnType<typeof setInterval> | undefined;
    /** Told apart from one closed while the owner was being asked. */
    #turn = 0;
    async open(heard: (samples: Int16Array) => void, lost: () => void): Promise<'open' | 'refused' | 'missing'> {
        const turn = ++this.#turn;
        // Made as the owner presses Call: later, a browser may not let it sound.
        const speaks = new AudioContext({ sampleRate: SPOKEN_RATE });
        this.#speaks = speaks;
        this.#until = 0;
        void speaks.resume();
        let stream: MediaStream;
        try {
            stream = await navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true, autoGainControl: true } });
        }
        catch (error) {
            return error instanceof DOMException && error.name === 'NotAllowedError' ? 'refused' : 'missing';
        }
        const stop = (): void => {
            for (const track of stream.getTracks())
                track.stop();
        };
        if (turn !== this.#turn) {
            stop();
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
            // Counted in looks and not by the clock, so a computer that slept isn't a microphone that stopped.
            let without = 0;
            capture.port.onmessage = (event: MessageEvent<unknown>) => {
                without = 0;
                if (turn === this.#turn && event.data instanceof Int16Array)
                    heard(event.data);
            };
            hears.createMediaStreamSource(stream).connect(capture);
            stream.getAudioTracks()[0]?.addEventListener('ended', () => {
                if (turn === this.#turn)
                    lost();
            });
            // A browser may hold sound back, as a phone does for a call of its own: it's asked for again.
            this.#looking = setInterval(() => {
                for (const context of [hears, speaks])
                    if (context.state !== 'running')
                        void context.resume();
                if (++without > LOOKS)
                    lost();
            }, LOOK_MS);
        }
        catch {
            return 'missing';
        }
        return 'open';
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
        this.#playing.add(source);
        source.onended = () => { this.#playing.delete(source); };
        const from = Math.max(this.#until, speaks.currentTime + (this.#until > speaks.currentTime ? 0 : HEADROOM_S));
        source.start(from);
        this.#until = from + buffer.duration;
    }
    sounding(): boolean {
        const speaks = this.#speaks;
        return speaks?.state === 'running' && speaks.currentTime < this.#until + TAIL_S && this.#until > 0;
    }
    hush(): void {
        for (const source of this.#playing)
            source.stop();
        this.#playing.clear();
        // The room still carries what was playing.
        this.#until = this.#until === 0 ? 0 : Math.min(this.#until, this.#speaks?.currentTime ?? 0);
    }
    close(): void {
        this.#turn++;
        clearInterval(this.#looking);
        this.hush();
        for (const track of this.#stream?.getTracks() ?? [])
            track.stop();
        void this.#hears?.close();
        void this.#speaks?.close();
        this.#stream = undefined;
        this.#hears = undefined;
        this.#speaks = undefined;
    }
}
/** The microphone and loudspeaker, where the browser gives a page any: over HTTPS, or on this computer. */
export function browserSound(): CallSound | undefined {
    return navigator.mediaDevices === undefined || typeof AudioWorkletNode === 'undefined' ? undefined : new BrowserSound();
}
