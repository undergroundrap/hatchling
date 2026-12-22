// The microphone's sound, as a call sends it (WO-049): one channel at 16,000
// samples a second, 1,600 at a time. It runs beside the page, so drawing the
// page never makes a gap in what's heard.
const RATE = 16000;
const PIECE = 1600;
/** What's heard while the microphone is let go of, as while it's muted. */
const NOTHING = new Float32Array(128);
class CallCapture extends AudioWorkletProcessor {
    constructor() {
        super();
        this.step = sampleRate / RATE;
        // What's been added up for the next sample, and how much of it is in.
        this.sum = 0;
        this.filled = 0;
        this.piece = new Int16Array(PIECE);
        this.at = 0;
    }
    put(value) {
        this.piece[this.at++] = Math.round(Math.max(-1, Math.min(1, value)) * 32767);
        if (this.at < PIECE)
            return;
        // With when it was recorded: a page that's held up takes it later.
        this.port.postMessage({ samples: this.piece, at: currentTime }, [this.piece.buffer]);
        this.piece = new Int16Array(PIECE);
        this.at = 0;
    }
    process(inputs) {
        const heard = inputs[0]?.[0] ?? NOTHING;
        for (const value of heard) {
            // Each sample out is the mean of those it spans, so what's too high
            // to carry isn't folded down into the voice.
            let left = 1;
            while (this.filled + left >= this.step) {
                const part = this.step - this.filled;
                this.put((this.sum + value * part) / this.step);
                left -= part;
                this.sum = 0;
                this.filled = 0;
            }
            this.sum += value * left;
            this.filled += left;
        }
        return true;
    }
}
registerProcessor('call-capture', CallCapture);
