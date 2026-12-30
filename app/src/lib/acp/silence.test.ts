import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { armSilence, silenceWait, SILENCE_STEPS } from './silence';

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

describe('silence', () => {
  it('waits the rest of the first step since the last activity', () => {
    expect(silenceWait(0, 10_000, 20_000)).toBe(20_000);
    expect(silenceWait(0, 0, 100_000)).toBe(0);
  });

  it('reports each step once, in order, and then stops arming timers', () => {
    const seen: number[] = [];
    armSilence(Date.now(), Date.now, (s) => seen.push(s));
    vi.advanceTimersByTime(30_000);
    expect(seen).toEqual([30]);
    vi.advanceTimersByTime(10 * 60_000);
    expect(seen).toEqual(SILENCE_STEPS);
    expect(vi.getTimerCount()).toBe(0);
  });

  it('does nothing once cancelled', () => {
    const seen: number[] = [];
    const stop = armSilence(Date.now(), Date.now, (s) => seen.push(s));
    stop();
    vi.advanceTimersByTime(10 * 60_000);
    expect(seen).toEqual([]);
    expect(vi.getTimerCount()).toBe(0);
  });
});
