import { describe, expect, it, vi } from 'vitest';
import { browserSpeaker, chunks } from './tts';

class Utter {
  lang = '';
  rate = 1;
  onend: (() => void) | null = null;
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
