import type { Task } from '../types';

export interface Delegation {
  task: Task;
  depth: number;
}

const MAX_DEPTH = 8;

export function delegatedBy(tasks: readonly Task[], task: Task | undefined): Task | undefined {
  if (!task || task.origin !== 'agent' || !task.parentId || task.status === 'pending') return undefined;
  const parent = tasks.find((x) => x.id === task.parentId);
  return parent?.quorum ? undefined : parent;
}

export function delegations(tasks: readonly Task[], root: Task | undefined): Delegation[] {
  if (!root) return [];
  const kids = new Map<string, Task[]>();
  const quorums = new Set(tasks.filter((t) => t.quorum).map((t) => t.id));
  for (const t of tasks) {
    if (t.origin !== 'agent' || !t.parentId || t.status === 'pending' || quorums.has(t.parentId)) continue;
    const list = kids.get(t.parentId);
    if (list) list.push(t);
    else kids.set(t.parentId, [t]);
  }
  const out: Delegation[] = [];
  const seen = new Set([root.id]);
  const walk = (id: string, depth: number) => {
    if (depth > MAX_DEPTH) return;
    for (const t of (kids.get(id) ?? []).sort((a, b) => a.createdAt.localeCompare(b.createdAt))) {
      if (seen.has(t.id)) continue;
      seen.add(t.id);
      out.push({ task: t, depth });
      walk(t.id, depth + 1);
    }
  };
  walk(root.id, 1);
  return out;
}

export function delegatedCost(list: readonly Delegation[]): number | null {
  const known = list.map((d) => d.task.cost?.cost).filter((c): c is number => typeof c === 'number');
  return known.length ? known.reduce((a, b) => a + b, 0) : null;
}

export function live(list: readonly Delegation[]): number {
  return list.filter((d) => d.task.status === 'auto' || d.task.status === 'in_progress').length;
}
