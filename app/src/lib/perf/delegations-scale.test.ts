import { describe, expect, it } from 'vitest';
import type { AcpSession } from '../acp/types';
import { delegations } from '../panel/delegations';
import type { Task } from '../types';

function fixture(n: number) {
  let reads = 0;
  const tasks = Array.from({ length: n }, (_, i) => {
    const target = { id: `t${i}`, number: i, title: `T${i}`, status: 'in_progress', origin: i % 2 ? 'agent' : 'user', parentId: i ? `t${Math.floor(i / 4)}` : null, createdAt: `2026-01-01T00:00:${String(i % 60).padStart(2, '0')}Z` } as Task;
    return new Proxy(target, {
      get(o, p) {
        reads++;
        return o[p as keyof Task];
      },
    });
  });
  return { tasks, reads: () => reads };
}

describe('delegations scale', () => {
  it('reads each task a bounded number of times however many tasks there are', () => {
    const run = (n: number) => {
      const f = fixture(n);
      delegations(f.tasks, f.tasks[0]);
      return f.reads();
    };
    const [small, big] = [run(200), run(2000)];
    expect(big).toBeLessThan(small * 11);
    expect(big / 2000).toBeLessThanOrEqual(8);
  });

  it('reads each ACP session a bounded number of times however many there are', () => {
    const run = (n: number) => {
      let reads = 0;
      const f = fixture(20);
      const acp = Array.from({ length: n }, (_, i) => new Proxy({ id: `s${i}`, agent: 'codex', cwd: '/w', state: 'busy', parent: `t${i % 20}`, createdAt: i } as AcpSession, { get: (o, p) => (reads++, o[p as keyof AcpSession]) }));
      delegations(f.tasks, f.tasks[0], acp);
      return reads;
    };
    const [small, big] = [run(200), run(2000)];
    expect(big).toBeLessThan(small * 11);
    expect(big / 2000).toBeLessThanOrEqual(8);
  });
});
