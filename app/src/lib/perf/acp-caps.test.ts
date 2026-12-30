import { describe, expect, it } from 'vitest';
import { acpProgress, planSteps } from '../acp/progress';
import { EMPTY_VIEW, reduce, type Stats } from '../acp/reduce';
import type { AcpEvent } from '../acp/types';

const run = (events: AcpEvent[]) => {
  const stats: Stats = { writes: 0 };
  let v = EMPTY_VIEW;
  for (let i = 0; i < events.length; i += 500) v = reduce(v, events.slice(i, i + 500), stats);
  return { v, stats };
};

const calls = (n: number): AcpEvent[] =>
  Array.from({ length: n }, (_, i): AcpEvent => ({ seq: i + 1, t: 'update', update: { sessionUpdate: 'tool_call', toolCallId: `c${i}`, title: 't', status: 'completed', rawOutput: 'y'.repeat(100) } }));

describe('ACP adversarial streams stay bounded', () => {
  it('caps the plan at 200 steps and each step text', () => {
    const entries = Array.from({ length: 5000 }, (_, i) => ({ content: 'z'.repeat(50000) + i, status: 'pending' }));
    const v = reduce(EMPTY_VIEW, [{ seq: 1, t: 'update', update: { sessionUpdate: 'plan', entries } }]);
    expect(v.plan!.length).toBe(200);
    expect(v.plan![0].content.length).toBeLessThanOrEqual(500);
    expect(planSteps(entries as never).length).toBe(200);
  });

  it('keeps a bounded number of blocks and work linear in events', () => {
    const small = run(calls(10000));
    const big = run(calls(40000));
    expect(big.v.blocks.length).toBeLessThanOrEqual(4000);
    expect(big.v.tools.size).toBeLessThanOrEqual(4000);
    expect(big.stats.writes / small.stats.writes).toBeLessThan(4.5);
  });

  it('keeps the tool index consistent after dropping old blocks', () => {
    const v = run([...calls(6000), { seq: 6001, t: 'update', update: { sessionUpdate: 'tool_call_update', toolCallId: 'c5999', title: 'late' } } as AcpEvent]).v;
    const i = v.tools.get('c5999')!;
    expect(v.blocks[i]).toMatchObject({ kind: 'tool', call: { title: 'late' } });
    expect(v.tools.has('c0')).toBe(false);
  });

  it('caps text and tool payload sizes', () => {
    const big = 'q'.repeat(2_000_000);
    const v = reduce(EMPTY_VIEW, [
      { seq: 1, t: 'update', update: { sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: big } } },
      { seq: 2, t: 'update', update: { sessionUpdate: 'tool_call', toolCallId: 'a', rawOutput: big, rawInput: { command: big }, content: Array.from({ length: 500 }, () => ({ type: 'content', content: { type: 'text', text: 'x' } })) } },
    ]);
    const a = v.blocks[0] as { text: string };
    expect(a.text.length).toBeLessThan(300_000);
    const t = v.blocks[1] as { call: { rawOutput: string; content: unknown[] } };
    expect(JSON.stringify(t.call).length).toBeLessThan(600_000);
    expect(t.call.content.length).toBeLessThanOrEqual(50);
  });

  it('caps the agents listed in the strip', () => {
    const evs: AcpEvent[] = [{ seq: 1, t: 'prompt', content: [{ type: 'text', text: 'go' }] }, ...Array.from({ length: 1500 }, (_, i): AcpEvent => ({ seq: i + 2, t: 'update', update: { sessionUpdate: 'tool_call', toolCallId: `a${i}`, title: 'd', status: 'in_progress', rawInput: { subagent_type: 'x' } } }))];
    expect(acpProgress(run(evs).v).agents.length).toBeLessThanOrEqual(200);
  });
});
