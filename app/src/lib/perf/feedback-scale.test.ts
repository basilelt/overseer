import { describe, expect, it } from 'vitest';
import { findIssueUrl, hideMachines, redact } from '../feedback/feedback';
import { expectLinearCpu } from './work';

const LINEAR = 30;

function per(fn: () => void): number {
  let n = 1;
  for (;;) {
    const t = performance.now();
    for (let i = 0; i < n; i++) fn();
    const ms = performance.now() - t;
    if (ms >= 5 || n >= 4096) return ms / n;
    n *= 2;
  }
}

function ratio(small: string, big: string): number {
  let best = Infinity;
  for (let i = 0; i < 5 && best >= LINEAR; i++) best = Math.min(best, per(() => findIssueUrl(big)) / per(() => findIssueUrl(small)));
  return best;
}

describe('ISSUE_URL scan scaling', () => {
  it('stays linear when a marker is followed by many short lines', () => {
    const text = (n: number) => `ISSUE_URL=${'a\n'.repeat(n)}`;
    expect(ratio(text(300), text(3000))).toBeLessThan(LINEAR);
  });

  it('stays linear with many markers', () => {
    const text = (n: number) => 'ISSUE_URL=https://github.com/o/r/is\n'.repeat(n);
    expect(ratio(text(100), text(1000))).toBeLessThan(LINEAR);
  });
});

describe('masking scaling', () => {
  const seeds = ['a.', 'token:', 'cookie:', 'token=\\', '"token":"', 'bearer ', '://a', 'a@', '@[', 'a:', '1.', '/home/a', 'token ', 'authorization: a ', '\\Users\\a', ' → a:', ' via ProxyJump a (b:1)'];

  it.each(seeds)('masks a long line of %j in time linear to its length', (seed) => {
    const line = (n: number) => seed.repeat(n);
    expectLinearCpu(() => void redact(line(1000)), () => void redact(line(10_000)));
  });

  it.each(seeds)('finds the machine names in a long line of %j in time linear to its length', (seed) => {
    const line = (n: number) => seed.repeat(n);
    expectLinearCpu(() => void hideMachines(line(1000)), () => void hideMachines(line(10_000)));
  });
});
