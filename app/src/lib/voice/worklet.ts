export const WORKLET_NAME = 'overseer-voice-meter';

export const WORKLET_SOURCE = `
class Meter extends AudioWorkletProcessor {
  constructor() {
    super();
    this.frame = new Float32Array(sampleRate / 50);
    this.n = 0;
    this.ring = Array.from({ length: 16 }, () => new Float32Array(this.frame.length));
    this.head = 0;
    this.count = 0;
    this.rms = [];
    this.out = [];
    this.cap = false;
    this.port.onmessage = (e) => {
      if (e.data === 'start') {
        this.cap = true;
        const k = Math.min(this.count, this.ring.length);
        for (let i = k; i > 0; i--) this.out.push(this.ring[(this.head - i + this.ring.length * 2) % this.ring.length].slice());
      } else if (e.data === 'stop') {
        this.cap = false;
        this.flush(true);
      }
    };
  }
  flush(done) {
    let n = 0;
    for (const c of this.out) n += c.length;
    const pcm = new Float32Array(n);
    let at = 0;
    for (const c of this.out) { pcm.set(c, at); at += c.length; }
    this.out = [];
    this.port.postMessage({ pcm, done }, [pcm.buffer]);
  }
  process(inputs) {
    const ch = inputs[0] && inputs[0][0];
    if (!ch) return true;
    for (let i = 0; i < ch.length; i++) {
      this.frame[this.n++] = ch[i];
      if (this.n < this.frame.length) continue;
      this.n = 0;
      let s = 0;
      for (let j = 0; j < this.frame.length; j++) s += this.frame[j] * this.frame[j];
      this.rms.push(Math.sqrt(s / this.frame.length));
      this.ring[this.head].set(this.frame);
      this.head = (this.head + 1) % this.ring.length;
      this.count++;
      if (this.cap) this.out.push(this.frame.slice());
      if (this.rms.length >= 5) {
        this.port.postMessage({ rms: this.rms });
        this.rms = [];
        if (this.cap) this.flush(false);
      }
    }
    return true;
  }
}
registerProcessor('${WORKLET_NAME}', Meter);
`;
