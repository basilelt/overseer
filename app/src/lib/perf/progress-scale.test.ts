import { describe, expect, it } from 'vitest';
import type { ChatEntry } from '../types';
import { deriveProgress } from '../chat/progress';
import { acpProgress } from '../acp/progress';
import { EMPTY_VIEW, reduce } from '../acp/reduce';
import type { AcpEvent } from '../acp/types';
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

const acpEvents = (n: number): AcpEvent[] => [
  { seq: 1, t: 'prompt', turn: 1, content: [{ type: 'text', text: 'go' }] } as AcpEvent,
  ...Array.from({ length: n }, (_, i) => ({ seq: i + 2, t: 'update', at: 1_700_000_000_000 + i, update: i % 2 ? { sessionUpdate: 'tool_call', toolCallId: `c${i}`, title: 't', status: i % 3 ? 'in_progress' : 'completed', rawInput: i % 4 === 1 ? { subagent_type: 'x' } : {} } : { sessionUpdate: 'plan', entries: [{ content: `s${i}`, status: 'pending', priority: 'high' }] } }) as AcpEvent),
];

describe('ACP progress derivation scales linearly with the events', () => {
  it('does work proportional to the blocks', () => {
    const run = (n: number) => () => {
      const v = reduce(EMPTY_VIEW, acpEvents(n));
      const c = { ...v, blocks: counted(v.blocks) };
      return () => void acpProgress(c);
    };
    expectLinear(run(100), run(1000));
  });
});
