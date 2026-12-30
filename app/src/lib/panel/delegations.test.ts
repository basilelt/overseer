import { describe, expect, it } from 'vitest';
import type { Task } from '../types';
import { delegatedBy, delegatedCost, delegations, live } from './delegations';

const mk = (id: string, parentId: string | null, over: Partial<Task> = {}): Task =>
  ({ id, number: Number(id.replace(/\D/g, '')) || 1, title: id, parentId, origin: 'agent', status: 'in_progress', agent: 'codex', createdAt: `2026-01-01T00:00:0${id.length}Z`, ...over }) as Task;

describe('delegations', () => {
  const root = mk('r', null, { origin: 'user' });
  const tasks = [root, mk('a', 'r'), mk('bb', 'a', { status: 'completed' }), mk('c', 'r', { origin: 'user' }), mk('x', null, { origin: 'user' })];

  it('lists agent-made descendants with their depth and skips user-made subtasks', () => {
    expect(delegations(tasks, root).map((d) => [d.task.id, d.depth])).toEqual([['a', 1], ['bb', 2]]);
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
    expect(delegations([a, b], a).map((d) => d.task.id)).toEqual(['b']);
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
});
