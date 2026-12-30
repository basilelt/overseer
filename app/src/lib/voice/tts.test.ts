import { describe, expect, it, vi } from 'vitest';
import { browserSpeaker, chunks, nativeSpeaker, pickSpeaker } from './tts';

class Utter {
  lang = '';
  rate = 1;
  onend: (() => void) | null = null;
  onstart: (() => void) | null = null;
  onerror: (() => void) | null = null;
  constructor(public text: string) {}
}

function synth() {
  const spoken: Utter[] = [];
  return { spoken, cancel: vi.fn(), speak: vi.fn((u: Utter) => spoken.push(u)) };
}

describe('chunks', () => {
  it('splits at sentences and keeps dotted names whole', () => {
    expect(chunks('Edit main.rs now. Then run it. Done.', 20)).toEqual(['Edit main.rs now.', 'Then run it. Done.']);
    expect(chunks('')).toEqual([]);
  });
});

describe('browserSpeaker', () => {
  it('speaks the chunks one after another then reports the end', () => {
    const s = synth();
    const done = vi.fn();
    const sp = browserSpeaker(s as unknown as SpeechSynthesis, Utter as never);
    sp.speak('First sentence here. Second sentence here.', 'fr', 1.1, done);
    expect(s.cancel).toHaveBeenCalled();
    const text = 'First sentence here. Second sentence here.'.length;
    expect(s.spoken[0].text.length).toBeLessThanOrEqual(text);
    expect(s.spoken[0]).toMatchObject({ lang: 'fr', rate: 1.1 });
    for (let i = 0; i < 5 && !done.mock.calls.length; i++) s.spoken[i]?.onend?.();
    expect(done).toHaveBeenCalledTimes(1);
  });

  it('stops without calling the end of the cancelled speech', () => {
    const s = synth();
    const done = vi.fn();
    const sp = browserSpeaker(s as unknown as SpeechSynthesis, Utter as never);
    sp.speak('One. Two.', '', 1, done);
    sp.stop();
    s.spoken[0].onend?.();
    s.spoken[0].onerror?.();
    expect(done).not.toHaveBeenCalled();
    expect(s.spoken).toHaveLength(1);
  });

  it('ends on a speech error', () => {
    const s = synth();
    const done = vi.fn();
    browserSpeaker(s as unknown as SpeechSynthesis, Utter as never).speak('Hi there.', '', 1, done);
    s.spoken[0].onerror?.();
    expect(done).toHaveBeenCalledTimes(1);
  });

  it('is unsupported and ends at once without a synthesizer', () => {
    const done = vi.fn();
    const sp = browserSpeaker(undefined, undefined);
    expect(sp.supported).toBe(false);
    sp.speak('Hello.', '', 1, done);
    sp.stop();
    expect(done).toHaveBeenCalledTimes(1);
  });
});

describe('speech start announcement', () => {
  it('browser speaker announces the start once, for the first chunk only', () => {
    const s = synth();
    const started = vi.fn();
    browserSpeaker(s as unknown as SpeechSynthesis, Utter as never).speak(`${'a'.repeat(120)}. ${'b'.repeat(120)}.`, '', 1, vi.fn(), started);
    s.spoken[0].onstart?.();
    expect(started).toHaveBeenCalledTimes(1);
    s.spoken[0].onend?.();
    expect(s.spoken[1].onstart).toBeNull();
  });

  it('browser speaker stays quiet for an utterance that was cancelled before it started', () => {
    const s = synth();
    const started = vi.fn();
    const sp = browserSpeaker(s as unknown as SpeechSynthesis, Utter as never);
    sp.speak('First sentence here.', '', 1, vi.fn(), started);
    sp.stop();
    s.spoken[0].onstart?.();
    expect(started).not.toHaveBeenCalled();
  });

  it('native speaker announces the start of its own utterance only', () => {
    const b = { speak: vi.fn(), stop: vi.fn() };
    const fns = new Map<string, Set<(e: Event) => void>>();
    const t = {
      addEventListener: (k: string, f: (e: Event) => void) => fns.set(k, (fns.get(k) ?? new Set()).add(f)),
      removeEventListener: (k: string, f: (e: Event) => void) => fns.get(k)?.delete(f),
    };
    const fire = (k: string, id: number) => fns.get(k)?.forEach((f) => f({ detail: { id } } as unknown as Event));
    const started = vi.fn();
    nativeSpeaker(b, t).speak('Hello there.', '', 1, vi.fn(), started);
    const id = b.speak.mock.calls[0][0] as number;
    fire('overseer:tts-start', id + 1);
    expect(started).not.toHaveBeenCalled();
    fire('overseer:tts-start', id);
    expect(started).toHaveBeenCalledTimes(1);
    fire('overseer:tts-end', id);
    expect(fns.get('overseer:tts-start')?.size).toBe(0);
  });
});

describe('nativeSpeaker', () => {
  function bridge() {
    return { speak: vi.fn(), stop: vi.fn() };
  }
  function target() {
    const fns = new Set<(e: Event) => void>();
    return { addEventListener: (_: string, f: (e: Event) => void) => fns.add(f), removeEventListener: (_: string, f: (e: Event) => void) => fns.delete(f), fire: (detail: unknown) => fns.forEach((f) => f({ detail } as unknown as Event)), fns };
  }

  it('is supported only when the Android bridge exists', () => {
    expect(nativeSpeaker(undefined, target()).supported).toBe(false);
    expect(nativeSpeaker(bridge(), target()).supported).toBe(true);
  });

  it('speaks through the bridge and reports the end of that utterance only', () => {
    const b = bridge();
    const t = target();
    const done = vi.fn();
    const sp = nativeSpeaker(b, t);
    sp.speak('Hello there.', 'fr', 1.2, done);
    const id = b.speak.mock.calls[0][0] as number;
    expect(b.speak).toHaveBeenCalledWith(id, 'Hello there.', 'fr', 1.2);
    t.fire({ id: id + 1 });
    expect(done).not.toHaveBeenCalled();
    t.fire({ id });
    expect(done).toHaveBeenCalledTimes(1);
    t.fire({ id });
    expect(done).toHaveBeenCalledTimes(1);
    expect(t.fns.size).toBe(0);
  });

  it('stop cancels the bridge and drops the pending end', () => {
    const b = bridge();
    const t = target();
    const done = vi.fn();
    const sp = nativeSpeaker(b, t);
    sp.speak('Hello there.', '', 1, done);
    const id = b.speak.mock.calls[0][0] as number;
    sp.stop();
    expect(b.stop).toHaveBeenCalled();
    t.fire({ id });
    expect(done).not.toHaveBeenCalled();
    expect(t.fns.size).toBe(0);
  });

  it('a new utterance replaces the one in flight without ending it', () => {
    const b = bridge();
    const t = target();
    const first = vi.fn();
    const sp = nativeSpeaker(b, t);
    sp.speak('One.', '', 1, first);
    sp.speak('Two.', '', 1, vi.fn());
    t.fire({ id: b.speak.mock.calls[0][0] });
    expect(first).not.toHaveBeenCalled();
  });

  it('ends at once for empty text', () => {
    const done = vi.fn();
    nativeSpeaker(bridge(), target()).speak('  ', '', 1, done);
    expect(done).toHaveBeenCalled();
  });
});

describe('pickSpeaker', () => {
  it('prefers the browser engine and falls back to the Android bridge', () => {
    expect(pickSpeaker({ synth: {} as SpeechSynthesis, bridge: bridge0(), target: undefined }).kind).toBe('browser');
    expect(pickSpeaker({ synth: undefined, bridge: bridge0(), target: undefined }).kind).toBe('native');
    expect(pickSpeaker({ synth: undefined, bridge: undefined, target: undefined }).kind).toBe('browser');
  });
});

const bridge0 = () => ({ speak: vi.fn(), stop: vi.fn() });
