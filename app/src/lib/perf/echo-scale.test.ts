import { afterEach, describe, expect, it, vi } from 'vitest';
import { EchoGuard, MAX_SPOKEN_WORDS } from '../voice/echo';

afterEach(() => vi.restoreAllMocks());

const words = (n: number, tag: string) => Array.from({ length: n }, (_, i) => `${tag}${i}x`).join(' ');

function normalized(transcript: string, after: number): number {
  const g = new EchoGuard(() => 0);
  g.begin(words(MAX_SPOKEN_WORDS, 's'));
  const spy = vi.spyOn(String.prototype, 'normalize');
  g.judge(transcript, { from: 3000, after });
  const n = spy.mock.calls.length;
  spy.mockRestore();
  return n;
}

describe('echo filter work is bounded', () => {
  it('compares nothing when the user goes on talking, whatever the length', () => {
    expect(normalized(words(4000, 't'), 1000)).toBe(0);
  });

  it('grows with the length of a transcript, not faster, 1x vs 10x', () => {
    const base = normalized('', 100);
    const one = normalized(words(100, 't'), 100) - base;
    const ten = normalized(words(1000, 't'), 100) - base;
    expect(one).toBeGreaterThan(0);
    expect(ten).toBeLessThanOrEqual(one * 11);
  });
});
