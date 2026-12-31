import { describe, expect, it } from 'vitest';
import type { ChatEntry, SubagentSummary } from '../types';
import { agentElapsed, deriveProgress, NO_PROGRESS, runElapsed, segments, visible, withDelegated } from './progress';

let n = 0;
const sub = (o: Partial<SubagentSummary> = {}): SubagentSummary => ({
  agentId: 'a',
  type: 'Explore',
  description: 'Map it',
  state: 'running',
  background: false,
  startedAt: '2026-10-30T10:00:00Z',
  endedAt: null,
  tokens: 10,
  toolCount: 2,
  lastActivity: 'Grep x',
  ...o,
});
const agentEntry = (o: Partial<SubagentSummary> = {}): ChatEntry => ({
  id: `e${n++}`, seq: n, rev: 0, at: null, kind: 'tool',
  tool: { name: 'Task', kind: 'task', label: 'Task', state: 'running', agent: sub(o) },
});
const tool = (label: string, state: 'running' | 'done' = 'running'): ChatEntry => ({
  id: `e${n++}`, seq: n, rev: 0, at: null, kind: 'tool', tool: { name: 'Edit', kind: 'edit', label, state },
});
const todos = (...s: ('pending' | 'in_progress' | 'completed')[]): ChatEntry => ({
  id: `e${n++}`, seq: n, rev: 0, at: null, kind: 'todos', todos: s.map((state, i) => ({ text: `s${i}`, state })),
});

describe('deriveProgress', () => {
  it('is empty without entries', () => {
    expect(deriveProgress([])).toEqual(NO_PROGRESS);
  });

  it('keeps the plan the daemon sends when its entry is outside the loaded window', () => {
    const plan = [{ text: 'a', state: 'completed' as const }, { text: 'b', state: 'in_progress' as const }];
    const p = deriveProgress([tool('x')], plan);
    expect(p.steps.map((s) => s.text)).toEqual(['a', 'b']);
    expect(p.current).toBe(1);
  });

  it('prefers the daemon plan over a plan entry, it is the latest one', () => {
    const p = deriveProgress([todos('pending')], [{ text: 'new', state: 'pending' }, { text: 'new2', state: 'pending' }]);
    expect(p.steps.map((s) => s.text)).toEqual(['new', 'new2']);
  });

  it('falls back to the plan entries when the daemon sends none', () => {
    expect(deriveProgress([todos('pending')], null).steps).toHaveLength(1);
  });

  it('takes the latest plan and counts done and current steps', () => {
    const p = deriveProgress([todos('pending'), todos('completed', 'completed', 'in_progress', 'pending')]);
    expect(p.steps).toHaveLength(4);
    expect(p.done).toBe(2);
    expect(p.current).toBe(2);
  });

  it('reports the running tool only while it runs', () => {
    expect(deriveProgress([tool('Edit a.rs')]).activity).toBe('Edit a.rs');
    expect(deriveProgress([tool('Edit a.rs', 'done')]).activity).toBeNull();
    expect(deriveProgress([tool('Bash x'), tool('Read y', 'done'), agentEntry()]).activity).toBe('Bash x');
  });

  it('counts running and failed sub-agents and the earliest running start', () => {
    const p = deriveProgress([
      agentEntry({ startedAt: '2026-10-30T10:02:00Z' }),
      agentEntry({ startedAt: '2026-10-30T10:01:00Z' }),
      agentEntry({ state: 'done', endedAt: '2026-10-30T10:01:30Z' }),
      agentEntry({ state: 'failed' }),
    ]);
    expect(p.agents).toHaveLength(4);
    expect(p.running).toBe(2);
    expect(p.failed).toBe(1);
    expect(p.startedAt).toBe('2026-10-30T10:01:00Z');
    expect(p.agents[2].activity).toBeNull();
    expect(p.agents[0].activity).toBe('Grep x');
  });

  it('forgets the running tool and finished agents of earlier turns', () => {
    const user: ChatEntry = { id: 'u', seq: 99, rev: 0, at: null, kind: 'user', text: 'next' };
    const p = deriveProgress([tool('Bash old'), agentEntry({ state: 'failed' }), agentEntry({ state: 'done' }), agentEntry(), user, agentEntry({ state: 'done' })]);
    expect(p.activity).toBeNull();
    expect(p.failed).toBe(0);
    expect(p.agents).toHaveLength(2);
    expect(p.running).toBe(1);
  });

  it('does not take a sub-agent for the running tool', () => {
    expect(deriveProgress([agentEntry()]).activity).toBeNull();
  });
});

describe('visible', () => {
  it('shows for running agents, or a busy session with an unfinished plan', () => {
    expect(visible(deriveProgress([agentEntry()]), false)).toBe(true);
    expect(visible(deriveProgress([todos('completed', 'pending')]), true)).toBe(true);
    expect(visible(deriveProgress([todos('completed', 'pending')]), false)).toBe(false);
    expect(visible(deriveProgress([todos('completed', 'completed')]), true)).toBe(false);
    expect(visible(NO_PROGRESS, true)).toBe(false);
    expect(visible(deriveProgress([agentEntry()]), false, false)).toBe(false);
  });
});

describe('segments', () => {
  it('maps one segment per step up to the cap', () => {
    expect(segments(deriveProgress([todos('completed', 'in_progress', 'pending')]).steps)).toEqual(['completed', 'in_progress', 'pending']);
  });

  it('buckets long plans into the cap, keeping the active and pending state', () => {
    const states = Array.from({ length: 30 }, (_, i) => (i < 10 ? 'completed' : i === 10 ? 'in_progress' : 'pending')) as ('completed' | 'in_progress' | 'pending')[];
    const seg = segments(deriveProgress([todos(...states)]).steps, 6);
    expect(seg).toHaveLength(6);
    expect(seg[0]).toBe('completed');
    expect(seg[2]).toBe('in_progress');
    expect(seg[5]).toBe('pending');
  });
});

describe('elapsed', () => {
  it('measures the run from its earliest running agent', () => {
    const p = deriveProgress([agentEntry()]);
    expect(runElapsed(p, Date.parse('2026-10-30T10:01:05Z'))).toBe(65_000);
    expect(runElapsed(NO_PROGRESS, 5)).toBe(0);
    expect(agentElapsed(p.agents[0], Date.parse('2026-10-30T10:00:10Z'))).toBe(10_000);
  });
});

describe('delegated children in the strip', () => {
  const task = (id: string, status: string, over: Record<string, unknown> = {}) =>
    ({ task: { id, title: `t-${id}`, agent: 'codex', status, createdAt: '2026-01-01T00:00:00Z', updatedAt: '2026-01-01T00:05:00Z', model: '', ...over }, depth: 1 }) as unknown as import('../panel/delegations').Delegation;
  const acp = (id: string, state: string, over: Record<string, unknown> = {}) =>
    ({ acp: { id, agent: 'goose', name: 'goose', title: null, state, needsInput: false, createdAt: 1767225600000, updatedAt: 1767225900000, ...over }, depth: 1 }) as unknown as import('../panel/delegations').Delegation;

  it('maps task and ACP children to sub-agent rows with their state', () => {
    const p = deriveProgress([], null, [task('a', 'in_progress'), task('b', 'in_testing'), task('c', 'completed', { error: 'boom' }), task('d', 'completed', { error: 'cancelled' }), acp('s', 'busy'), acp('n', 'ready', { needsInput: true }), acp('f', 'failed'), acp('r', 'ready', { title: 'done work' })]);
    expect(p.agents.map((a) => [a.id, a.state])).toEqual([['task:a', 'running'], ['task:b', 'done'], ['task:c', 'failed'], ['task:d', 'done'], ['acp:s', 'running'], ['acp:n', 'running'], ['acp:f', 'failed'], ['acp:r', 'done']]);
    expect(p.running).toBe(3);
    expect(p.failed).toBe(2);
    expect(p.agents[7].description).toBe('done work');
    expect(p.agents[5].activity).toBe('Needs input');
    expect(p.startedAt).toBe('2026-01-01T00:00:00.000Z');
    expect(visible(p, false)).toBe(true);
  });

  it('adds nothing without children and does not duplicate a row', () => {
    expect(deriveProgress([], null, [])).toEqual(NO_PROGRESS);
    const once = deriveProgress([], null, [task('a', 'auto')]);
    expect(withDelegated(once, [task('a', 'auto')]).agents).toHaveLength(1);
  });

  it('drops children that ended before the current request and keeps running ones', () => {
    const user = (at: string): ChatEntry => ({ id: at, seq: 1, rev: 1, at, kind: 'user', text: 'go' });
    const kids = [task('old', 'completed', { error: 'boom' }), task('run', 'in_progress'), task('new', 'completed', { error: 'boom', updatedAt: '2026-01-01T00:20:00Z' }), acp('gone', 'failed')];
    const p = deriveProgress([user('2026-01-01T00:00:00Z'), user('2026-01-01T00:10:00Z')], null, kids);
    expect(p.agents.map((a) => a.id)).toEqual(['task:run', 'task:new']);
    expect(p.failed).toBe(1);
    const tail = deriveProgress([{ ...user('2026-01-01T00:10:00Z'), kind: 'assistant' }], null, kids);
    expect(tail.agents).toHaveLength(4);
  });

  it('tolerates unparseable dates', () => {
    const p = deriveProgress([], null, [task('a', 'auto', { createdAt: 'nope' })]);
    expect(p.agents[0].startedAt).toBeNull();
  });
});
