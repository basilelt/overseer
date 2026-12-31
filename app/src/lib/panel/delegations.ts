import type { AcpSession } from '../acp/types';
import type { Task } from '../types';

export type Delegation = { depth: number } & ({ task: Task; acp?: undefined } | { acp: AcpSession; task?: undefined });

export type AcpDelegationState = 'running' | 'input' | 'done' | 'stopped' | 'failed';

const MAX_DEPTH = 8;

export function acpDelegationState(s: Pick<AcpSession, 'state' | 'needsInput' | 'turnError' | 'stopReason'>): AcpDelegationState {
  if (s.state === 'starting' || s.state === 'busy') return s.needsInput ? 'input' : 'running';
  if (s.state === 'auth_required' || (s.needsInput && s.state === 'ready')) return 'input';
  if (s.state === 'failed' || s.turnError || s.stopReason === 'interrupted') return 'failed';
  return s.state === 'ready' || s.stopReason === 'end_turn' ? 'done' : 'stopped';
}

const startedAt = (d: Delegation): number => {
  const c = d.task ? d.task.createdAt : d.acp.createdAt;
  const n = typeof c === 'number' ? c : Date.parse(String(c ?? ''));
  return Number.isNaN(n) ? 0 : n;
};

export function delegatedBy(tasks: readonly Task[], task: Task | undefined): Task | undefined {
  if (!task || task.origin !== 'agent' || !task.parentId || task.status === 'pending') return undefined;
  const parent = tasks.find((x) => x.id === task.parentId);
  return parent?.quorum ? undefined : parent;
}

export function delegations(tasks: readonly Task[], root: { id: string } | undefined, acp: readonly AcpSession[] = []): Delegation[] {
  if (!root) return [];
  const kids = new Map<string, Delegation[]>();
  const quorums = new Set(tasks.filter((t) => t.quorum).map((t) => t.id));
  const add = (parent: string, d: Delegation) => {
    const list = kids.get(parent);
    if (list) list.push(d);
    else kids.set(parent, [d]);
  };
  for (const t of tasks) {
    if (t.origin !== 'agent' || !t.parentId || t.status === 'pending' || quorums.has(t.parentId)) continue;
    add(t.parentId, { task: t, depth: 0 });
  }
  for (const s of acp) if (s.parent && !quorums.has(s.parent)) add(s.parent, { acp: s, depth: 0 });
  const out: Delegation[] = [];
  const seen = new Set([root.id]);
  const walk = (id: string, depth: number) => {
    if (depth > MAX_DEPTH) return;
    for (const d of (kids.get(id) ?? []).sort((a, b) => startedAt(a) - startedAt(b))) {
      const own = d.task ? d.task.id : d.acp.id;
      if (seen.has(own)) continue;
      seen.add(own);
      out.push({ ...d, depth });
      if (d.task) walk(own, depth + 1);
    }
  };
  walk(root.id, 1);
  return out;
}

export function delegatedCost(list: readonly Delegation[]): number | null {
  const known = list.map((d) => d.task?.cost?.cost).filter((c): c is number => typeof c === 'number');
  return known.length ? known.reduce((a, b) => a + b, 0) : null;
}

export function live(list: readonly Delegation[]): number {
  return list.filter((d) => (d.task ? d.task.status === 'auto' || d.task.status === 'in_progress' : ['running', 'input'].includes(acpDelegationState(d.acp)))).length;
}
