import { describe, expect, it } from 'vitest';
import { FRAME_MS, Vad } from './vad';

const feed = (v: Vad, level: number, ms: number) => {
  const out: (string | null)[] = [];
  for (let i = 0; i < ms / FRAME_MS; i++) out.push(v.push(level));
  return out.filter(Boolean);
};

describe('Vad', () => {
  it('stays silent on a quiet room', () => {
    const v = new Vad();
    expect(feed(v, 0.003, 5000)).toEqual([]);
    expect(v.speaking).toBe(false);
  });

  it('starts after a sustained burst and ends after the pause', () => {
    const v = new Vad();
    feed(v, 0.003, 500);
    expect(feed(v, 0.1, 400)).toEqual(['start']);
    expect(v.speaking).toBe(true);
    expect(feed(v, 0.002, 600)).toEqual([]);
    expect(feed(v, 0.002, 400)).toEqual(['end']);
    expect(v.speaking).toBe(false);
  });

  it('ignores a click shorter than the start window', () => {
    const v = new Vad();
    feed(v, 0.003, 300);
    expect(feed(v, 0.2, 60)).toEqual([]);
    expect(feed(v, 0.003, 300)).toEqual([]);
  });

  it('keeps the turn open across short pauses', () => {
    const v = new Vad();
    feed(v, 0.003, 500);
    feed(v, 0.1, 400);
    expect(feed(v, 0.002, 500)).toEqual([]);
    feed(v, 0.1, 200);
    expect(feed(v, 0.002, 500)).toEqual([]);
    expect(v.speaking).toBe(true);
  });

  it('adapts its threshold to a noisy room', () => {
    const v = new Vad();
    feed(v, 0.02, 3000);
    expect(feed(v, 0.03, 600)).toEqual([]);
    expect(feed(v, 0.2, 400)).toEqual(['start']);
  });

  it('needs louder and longer speech while the assistant talks', () => {
    const v = new Vad();
    feed(v, 0.003, 500);
    v.setStrict(true);
    expect(feed(v, 0.03, 600)).toEqual([]);
    expect(feed(v, 0.2, 200)).toEqual([]);
    expect(feed(v, 0.2, 200)).toEqual(['start']);
  });

  it('honours a configured pause length and reset', () => {
    const v = new Vad();
    feed(v, 0.003, 500);
    v.setHang(300);
    feed(v, 0.1, 400);
    expect(feed(v, 0.002, 400)).toEqual(['end']);
    feed(v, 0.1, 400);
    v.reset();
    expect(v.speaking).toBe(false);
  });
});
