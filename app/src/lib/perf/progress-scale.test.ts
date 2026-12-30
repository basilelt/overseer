import { describe, expect, it } from 'vitest';
import type { ChatEntry } from '../types';
import { deriveProgress } from '../chat/progress';
import { counted, expectLinear } from './work';

const entries = (n: number): ChatEntry[] =>
  Array.from({ length: n }, (_, i) => ({
    id: `e${i}`, seq: i, rev: 0, at: null, kind: 'tool',
    tool: { name: 'Task', kind: 'task', label: 't', state: 'running', agent: { agentId: `a${i}`, type: 'x', description: 'd', state: i % 3 ? 'running' : 'done', background: false, startedAt: '2026-10-30T10:00:00Z', endedAt: null, tokens: 1, toolCount: 1, lastActivity: null } },
  })) as ChatEntry[];

describe('progress derivation scales linearly with the sub-agent count', () => {
  it('does work proportional to the entries', () => {
    const run = (n: number) => () => {
      const e = entries(n);
      const c = counted(e);
      return () => void deriveProgress(c);
    };
    expectLinear(run(100), run(1000));
  });
});
