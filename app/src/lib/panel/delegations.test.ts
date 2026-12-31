import { describe, expect, it } from 'vitest';
import type { Task } from '../types';
import type { AcpSession } from '../acp/types';
import { acpDelegationState, delegatedBy, delegatedCost, delegations, live } from './delegations';

const mk = (id: string, parentId: string | null, over: Partial<Task> = {}): Task =>
  ({ id, number: Number(id.replace(/\D/g, '')) || 1, title: id, parentId, origin: 'agent', status: 'in_progress', agent: 'codex', createdAt: `2026-01-01T00:00:0${id.length}Z`, ...over }) as Task;

describe('delegations', () => {
  const root = mk('r', null, { origin: 'user' });
  const tasks = [root, mk('a', 'r'), mk('bb', 'a', { status: 'completed' }), mk('c', 'r', { origin: 'user' }), mk('x', null, { origin: 'user' })];

  it('lists agent-made descendants with their depth and skips user-made subtasks', () => {
    expect(delegations(tasks, root).map((d) => [d.task?.id, d.depth])).toEqual([['a', 1], ['bb', 2]]);
  });

  it('is empty without a task or without delegations', () => {
    expect(delegations(tasks, undefined)).toEqual([]);
    expect(delegations(tasks, tasks[4])).toEqual([]);
  });

  it('leaves out side tasks an agent only filed and the workers of a quorum', () => {
    const boss = mk('q', null, { origin: 'user', quorum: { workers: ['codex'], reviewers: ['claude'] } as Task['quorum'] });
    const all = [boss, mk('w', 'q'), mk('f', 'q', { status: 'pending' }), root, mk('p', 'r', { status: 'pending' })];
    expect(delegations(all, boss)).toEqual([]);
    expect(delegations(all, root)).toEqual([]);
    expect(delegatedBy(all, all[1])).toBeUndefined();
    expect(delegatedBy(all, all[4])).toBeUndefined();
  });

  it('survives a parent cycle', () => {
    const a = mk('a', 'b');
    const b = mk('b', 'a');
    expect(delegations([a, b], a).map((d) => d.task?.id)).toEqual(['b']);
  });

  it('names who delegated a task, only for agent-made ones', () => {
    expect(delegatedBy(tasks, tasks[1])?.id).toBe('r');
    expect(delegatedBy(tasks, tasks[3])).toBeUndefined();
    expect(delegatedBy(tasks, undefined)).toBeUndefined();
  });

  it('sums the known costs and counts the running ones', () => {
    const list = delegations(
      [root, mk('a', 'r', { cost: { cost: 0.5 } as Task['cost'] }), mk('bb', 'a', { status: 'completed', cost: { cost: 0.25 } as Task['cost'] }), mk('c', 'r', { status: 'auto' })],
      root
    );
    expect(delegatedCost(list)).toBe(0.75);
    expect(delegatedCost([])).toBeNull();
    expect(live(list)).toBe(2);
  });

  describe('ACP children', () => {
    const at = (iso: string) => Date.parse(`2026-01-01T${iso}Z`);
    const acp = (id: string, parent: string | null, over: Partial<AcpSession> = {}): AcpSession => ({ id, agent: 'codex', name: 'Codex CLI', cwd: '/w', parent, state: 'busy', createdAt: at('00:00:05'), ...over });

    it('lists ACP sessions next to task children, ordered by creation time', () => {
      const list = delegations(tasks, root, [acp('s1', 'r', { createdAt: at('00:00:00.500') }), acp('s2', 'r'), acp('s3', 'a', { createdAt: at('00:00:01.500') })]);
      expect(list.map((d) => [d.task?.id ?? d.acp?.id, d.depth])).toEqual([['s1', 1], ['a', 1], ['s3', 2], ['bb', 2], ['s2', 1]]);
    });

    it('ignores sessions with another parent, no parent or a quorum parent, and never nests below one', () => {
      const boss = mk('q', null, { origin: 'user', quorum: { workers: ['codex'], reviewers: ['claude'] } as Task['quorum'] });
      expect(delegations([root, boss], root, [acp('o', 'zz'), acp('n', null), acp('q1', 'q'), acp('child', 's1'), acp('s1', 'r')]).map((d) => d.acp?.id)).toEqual(['s1']);
      expect(delegations([boss], boss, [acp('q1', 'q')])).toEqual([]);
    });

    it('lists the same session once and is empty without a root', () => {
      expect(delegations([root], root, [acp('s1', 'r'), acp('s1', 'r')])).toHaveLength(1);
      expect(delegations([root], undefined, [acp('s1', 'r')])).toEqual([]);
    });

    it('counts running and waiting sessions as live and adds no cost', () => {
      const list = delegations([root], root, [acp('a1', 'r'), acp('a2', 'r', { state: 'ready', needsInput: true }), acp('a3', 'r', { state: 'starting' }), acp('a4', 'r', { state: 'ready' }), acp('a5', 'r', { state: 'stopped', needsInput: true })]);
      expect(live(list)).toBe(3);
      expect(delegatedCost(list)).toBeNull();
    });

    it('maps the ACP state to the task status language', () => {
      const st = (state: AcpSession['state'], needsInput = false) => acpDelegationState({ state, needsInput });
      expect([st('starting'), st('busy'), st('ready'), st('ready', true), st('stopped'), st('failed'), st('auth_required')]).toEqual(['running', 'running', 'done', 'input', 'stopped', 'failed', 'input']);
    });

    it('shows how the last turn went once the agent is stopped', () => {
      const st = (o: Partial<AcpSession>) => acpDelegationState({ state: 'stopped', ...o });
      expect(st({ stopReason: 'end_turn' })).toBe('done');
      expect(st({ stopReason: 'cancelled' })).toBe('stopped');
      expect(st({ stopReason: 'interrupted' })).toBe('failed');
      expect(st({ stopReason: 'error', turnError: 'overloaded' })).toBe('failed');
      expect(st({ state: 'ready', stopReason: 'error', turnError: 'overloaded' })).toBe('failed');
      expect(st({ state: 'busy', turnError: null })).toBe('running');
    });
  });
});
