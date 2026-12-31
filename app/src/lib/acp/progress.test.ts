import { describe, expect, it } from 'vitest';
import { acpProgress, agentSummary, delegateOf, harnessOf, planSteps } from './progress';
import { EMPTY_VIEW, reduce } from './reduce';
import { entryOf } from './entries';
import type { AcpEvent, AcpSession } from './types';

const ev = (seq: number, e: Partial<AcpEvent>): AcpEvent => ({ seq, t: 'update', at: 1_700_000_000_000 + seq * 1000, ...e }) as AcpEvent;
const up = (seq: number, update: AcpEvent['update']) => ev(seq, { update });
const prompt = (seq: number) => ev(seq, { t: 'prompt', turn: 1, content: [{ type: 'text', text: 'go' }] });
const session = (o: Partial<AcpSession> = {}): AcpSession => ({ id: 's', agent: 'opencode', cwd: '/', state: 'busy', ...o });

describe('acpProgress', () => {
  it('maps plan entries with status and priority', () => {
    const v = reduce(EMPTY_VIEW, [prompt(1), up(2, { sessionUpdate: 'plan', entries: [{ content: 'a', status: 'completed', priority: 'low' }, { content: 'b', status: 'in_progress', priority: 'high' }, { content: 'c', status: 'weird' }, { content: ' ', status: 'pending' }] })]);
    const p = acpProgress(v);
    expect(p.steps).toEqual([{ text: 'a', state: 'completed', priority: 'low' }, { text: 'b', state: 'in_progress', priority: 'high' }, { text: 'c', state: 'pending' }]);
    expect(p.done).toBe(1);
    expect(p.current).toBe(1);
  });

  it('falls back to the session plan and tolerates none', () => {
    expect(acpProgress(EMPTY_VIEW, session({ plan: [{ content: 'x', status: 'pending' }] })).steps).toHaveLength(1);
    expect(acpProgress(EMPTY_VIEW)).toEqual(acpProgress(EMPTY_VIEW, null));
    expect(planSteps(null)).toEqual([]);
  });

  it('shows the running tool of the current turn and clears it when done', () => {
    const base = [prompt(1), up(2, { sessionUpdate: 'tool_call', toolCallId: 'c', title: 'Run ls', kind: 'execute', status: 'in_progress' })];
    expect(acpProgress(reduce(EMPTY_VIEW, base)).activity).toBe('Run ls');
    const done = reduce(EMPTY_VIEW, [...base, up(3, { sessionUpdate: 'tool_call_update', toolCallId: 'c', status: 'completed' })]);
    expect(acpProgress(done).activity).toBeNull();
  });

  it('ignores tools of earlier turns', () => {
    const v = reduce(EMPTY_VIEW, [prompt(1), up(2, { sessionUpdate: 'tool_call', toolCallId: 'c', title: 'old', status: 'in_progress' }), ev(3, { t: 'turn_end', turn: 1, stopReason: 'end_turn' }), prompt(4)]);
    expect(acpProgress(v).activity).toBeNull();
  });

  it('turns delegating tool calls into agents with state, times and model', () => {
    const v = reduce(EMPTY_VIEW, [
      prompt(1),
      up(2, { sessionUpdate: 'tool_call', toolCallId: 'a', title: 'Task', kind: 'other', status: 'in_progress', rawInput: { subagent_type: 'Explore', description: 'Map it', model: 'haiku' } }),
      up(3, { sessionUpdate: 'tool_call', toolCallId: 'b', title: 'Task', status: 'in_progress', rawInput: { subagent_type: 'Plan', prompt: 'p' } }),
      up(4, { sessionUpdate: 'tool_call_update', toolCallId: 'b', status: 'failed' }),
    ]);
    const p = acpProgress(v);
    expect(p.running).toBe(1);
    expect(p.failed).toBe(1);
    expect(p.agents[0]).toMatchObject({ id: 'tool-a', name: 'Explore', description: 'Map it', state: 'running', model: 'haiku' });
    expect(p.agents[1]).toMatchObject({ name: 'Plan', description: 'p', state: 'failed' });
    expect(p.agents[1].endedAt).not.toBeNull();
    expect(p.startedAt).toBe(new Date(1_700_000_002_000).toISOString());
    expect(p.activity).toBeNull();
  });

  it('carries the harness and the model name only when known', () => {
    const s = session({ agentInfo: { name: 'OpenCode' }, models: { currentModelId: 'm1', availableModels: [{ modelId: 'm1', name: 'GPT' }] } });
    expect(harnessOf(s)).toEqual({ harness: 'OpenCode', model: 'GPT' });
    expect(harnessOf(session({ models: { currentModelId: 'raw' } }))).toEqual({ harness: 'opencode', model: 'raw' });
    expect(harnessOf(null)).toEqual({});
    expect(acpProgress(EMPTY_VIEW, s)).toMatchObject({ harness: 'OpenCode', model: 'GPT' });
    expect('harness' in acpProgress(EMPTY_VIEW)).toBe(false);
  });

  it('detects delegation only from the tool input', () => {
    expect(delegateOf({ toolCallId: 'x', rawInput: { command: 'ls' } })).toBeNull();
    expect(delegateOf({ toolCallId: 'x', rawInput: 'str' })).toBeNull();
    expect(delegateOf({ toolCallId: 'x', title: 'T', rawInput: { agent_type: 'A' } })).toMatchObject({ type: 'A', description: 'T' });
  });

  it('gives the transcript a sub-agent card for a delegating call', () => {
    const v = reduce(EMPTY_VIEW, [prompt(1), up(2, { sessionUpdate: 'tool_call', toolCallId: 'a', title: 'Task', status: 'completed', rawInput: { subagent_type: 'Explore', description: 'd' } })]);
    const e = entryOf(v.blocks[1])!;
    expect(e.tool?.agent).toMatchObject({ type: 'Explore', state: 'done' });
    expect(agentSummary(v.blocks[1] as never)?.endedAt).not.toBeNull();
    const plain = reduce(EMPTY_VIEW, [up(1, { sessionUpdate: 'tool_call', toolCallId: 'z', title: 'ls', status: 'completed' })]);
    expect(entryOf(plain.blocks[0])?.tool?.agent).toBeUndefined();
  });

  it('survives hostile payloads', () => {
    expect(planSteps({ a: 1 } as never)).toEqual([]);
    expect(planSteps([{ content: 'x', status: 'constructor' }] as never)[0].state).toBe('pending');
    expect(acpProgress(EMPTY_VIEW, session({ plan: 5 as never })).steps).toEqual([]);
    const v = reduce(EMPTY_VIEW, [prompt(1), up(2, { sessionUpdate: 'tool_call', toolCallId: 'c', title: { x: 1 } as never, status: 'in_progress' })]);
    expect(acpProgress(v).activity).toBeNull();
  });
});

describe('acpProgress with delegated children', () => {
  it('lists delegated sessions as sub-agent rows', () => {
    const d = [{ acp: { id: 's1', agent: 'goose', name: 'goose', title: 'dig', state: 'busy', needsInput: false, createdAt: 1767225600000, updatedAt: 1767225600000 }, depth: 1 }] as unknown as Parameters<typeof acpProgress>[2];
    const p = acpProgress(EMPTY_VIEW, null, d);
    expect(p.agents.map((a) => [a.id, a.state, a.description])).toEqual([['acp:s1', 'running', 'dig']]);
    expect(p.running).toBe(1);
  });

  it('drops sessions that ended before the last prompt', () => {
    const kid = (id: string, state: string, updatedAt: number) => ({ acp: { id, agent: 'goose', name: 'goose', title: null, state, needsInput: false, createdAt: 1000, updatedAt }, depth: 1 });
    const d = [kid('old', 'failed', 2000), kid('run', 'busy', 2000), kid('new', 'failed', 9000)] as unknown as Parameters<typeof acpProgress>[2];
    const v = { ...EMPTY_VIEW, blocks: [{ id: 'u', seq: 1, kind: 'user' as const, text: 'go', at: 5000 }] };
    expect(acpProgress(v, null, d).agents.map((a) => a.id)).toEqual(['acp:run', 'acp:new']);
  });

  it('does not count a running agent once the session is idle', () => {
    const v = reduce(EMPTY_VIEW, [prompt(1), up(2, { sessionUpdate: 'tool_call', toolCallId: 'a', title: 'Task', kind: 'other', status: 'in_progress', rawInput: { subagent_type: 'Explore', description: 'Map it' } })]);
    expect(acpProgress(v, session({ state: 'busy' })).running).toBe(1);
    expect(acpProgress(v, null).running).toBe(1);
    const ended = reduce(v, [ev(3, { t: 'turn_end', turn: 1, stopReason: 'end_turn' })]);
    const idle = acpProgress(ended, session({ state: 'ready' }));
    expect(idle.running).toBe(0);
    expect(idle.agents[0].state).toBe('done');
    expect(acpProgress(v, session({ state: 'stopped' })).agents[0].state).toBe('stopped');
    expect(acpProgress(v, session({ state: 'stopped' })).running).toBe(0);
    expect(acpProgress(v, session({ state: 'ready' })).running).toBe(1);
  });
});
