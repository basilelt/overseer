import { afterEach, describe, expect, it, vi } from 'vitest';
import { MAX_ALIGN_WORDS, MAX_SPOKEN_WORDS, stripEcho } from '../voice/echo';

afterEach(() => vi.unstubAllGlobals());

const words = (n: number, tag: string) => Array.from({ length: n }, (_, i) => `${tag}${i}x`).join(' ');

function cells(transcript: string, spoken: string): number {
  let total = 0;
  const Real = Uint16Array;
  vi.stubGlobal(
    'Uint16Array',
    new Proxy(Real, {
      construct(target, args) {
        total += Number(args[0]);
        return Reflect.construct(target, args);
      },
    }),
  );
  stripEcho(transcript, spoken);
  vi.unstubAllGlobals();
  return total;
}

describe('echo stripping work is bounded', () => {
  const spoken = words(MAX_SPOKEN_WORDS * 4, 's');
  const bound = 2 * (MAX_ALIGN_WORDS + 1) * (3 * MAX_SPOKEN_WORDS + 1);

  it('grows with a short transcript but stays under the cap bound for 10x and 100x input', () => {
    const one = cells(words(40, 't'), spoken);
    const ten = cells(words(400, 't'), spoken);
    const hundred = cells(words(4000, 't'), spoken);
    expect(one).toBeLessThan(ten);
    expect(ten).toBeLessThanOrEqual(bound);
    expect(hundred).toBe(ten);
  });

  it('does not grow with the length of the spoken reply past its cap', () => {
    const t = words(100, 't');
    expect(cells(t, words(MAX_SPOKEN_WORDS * 10, 's'))).toBe(cells(t, words(MAX_SPOKEN_WORDS, 's')));
  });
});
