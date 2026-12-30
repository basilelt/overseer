import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import { WORKLET_NAME, WORKLET_URL } from './worklet';

describe('voice worklet', () => {
  it('is loaded from a same-origin file, never a blob or data URL the app CSP would refuse', () => {
    expect(WORKLET_URL()).toMatch(/^https?:\/\/[^/]+(\/.*)?\/voice-worklet\.js$/);
  });

  it('resolves against the page base so the web build under a sub-path still finds it', () => {
    expect(WORKLET_URL()).toBe(new URL(`${import.meta.env.BASE_URL}voice-worklet.js`, 'http://localhost/').href);
  });

  it('ships a processor registered under the name the microphone uses', () => {
    const src = readFileSync('public/voice-worklet.js', 'utf8');
    expect(src).toContain(`registerProcessor('${WORKLET_NAME}'`);
  });

  it('keeps a moment of sound from before a capture, but does not repeat it when a capture goes on', () => {
    const sent: { pcm?: Float32Array }[] = [];
    let Meter!: new () => { process(i: Float32Array[][]): boolean; port: { onmessage(e: { data: string | number }): void } };
    class Base {
      port = { postMessage: (d: { pcm?: Float32Array }) => sent.push(d), onmessage: () => {} };
    }
    new Function('AudioWorkletProcessor', 'registerProcessor', 'sampleRate', readFileSync('public/voice-worklet.js', 'utf8'))(Base, (_: string, c: typeof Meter) => (Meter = c), 16000);
    const m = new Meter();
    let at = 0;
    const feed = (frames: number) => {
      for (let i = 0; i < frames; i++) m.process([[Float32Array.from({ length: 320 }, () => at)]]), at++;
    };
    const taken = () => sent.splice(0).flatMap((d) => (d.pcm ? [...d.pcm].filter((_, i) => i % 320 === 0) : []));
    feed(20);
    sent.length = 0;
    m.port.onmessage({ data: 16 });
    feed(3);
    m.port.onmessage({ data: 'stop' });
    expect(taken()).toEqual(Array.from({ length: 19 }, (_, i) => i + 4));
    m.port.onmessage({ data: 0 });
    feed(3);
    m.port.onmessage({ data: 'stop' });
    expect(taken()).toEqual([23, 24, 25]);
    feed(60);
    sent.length = 0;
    m.port.onmessage({ data: 500 });
    m.port.onmessage({ data: 'stop' });
    expect(taken()).toHaveLength(50);
    m.port.onmessage({ data: 0 });
    feed(5);
    m.port.onmessage({ data: 'stop' });
    feed(2);
    taken();
    m.port.onmessage({ data: 50 });
    m.port.onmessage({ data: 'stop' });
    expect(taken()).toEqual([91, 92]);
  });
});
