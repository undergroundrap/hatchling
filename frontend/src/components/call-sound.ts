// The browser's microphone and loudspeaker, as a call uses them (WO-049). The
// microphone is open only while a call is, and what it hears is kept nowhere.
import type { CallSound } from '../session/call.js';
/** The rate of an answer read out. */
const SPOKEN_RATE = 24000;
/** How far ahead the first sound of an answer is put, so it doesn't start with a gap. */
const HEADROOM_S = 0.08;
class BrowserSound implements CallSound {
    #stream: MediaStream | undefined;
    #hears: AudioContext | undefined;
    #speaks: AudioContext | undefined;
    readonly #playing = new Set<AudioBufferSourceNode>();
    /** When what's been given to play is over, on the loudspeaker's clock. */
    #until = 0;
    /** Told apart from one closed while the owner was being asked. */
    #turn = 0;
    async open(heard: (samples: Int16Array) => void, lost: () => void): Promise<'open' | 'refused' | 'missing'> {
        const turn = ++this.#turn;
        // Made as the owner presses Call: later, a browser may not let it sound.
        const speaks = new AudioContext({ sampleRate: SPOKEN_RATE });
        this.#speaks = speaks;
        this.#until = 0;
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
        const hears = new AudioContext();
        this.#hears = hears;
        try {
            await hears.audioWorklet.addModule('./call-capture.js');
        }
        catch {
            return 'missing';
        }
        if (turn !== this.#turn)
            return 'missing';
        const capture = new AudioWorkletNode(hears, 'call-capture', { numberOfOutputs: 0 });
        capture.port.onmessage = (event: MessageEvent<unknown>) => {
            if (turn === this.#turn && event.data instanceof Int16Array)
                heard(event.data);
        };
        hears.createMediaStreamSource(stream).connect(capture);
        stream.getAudioTracks()[0]?.addEventListener('ended', () => {
            if (turn === this.#turn)
                lost();
        });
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
    hush(): void {
        for (const source of this.#playing)
            source.stop();
        this.#playing.clear();
        this.#until = 0;
    }
    close(): void {
        this.#turn++;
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
