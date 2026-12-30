import type { Task, TaskStatus } from '../types';
import { FINISHED_STATUSES, isDone, isQueued, SESSION_STATUSES } from './task-status';

export const isSession = (t: Task): boolean => t.origin === 'session';

export function taskForItem(tasks: Task[], item: { lineId?: string | null; termId?: string | null } | undefined): Task | undefined {
  if (!item) return undefined;
  return tasks.find((t) => (item.lineId && t.lineId === item.lineId) || (item.termId && t.termId === item.termId));
}

export function movableStatuses(task: Task): TaskStatus[] {
  return [...(isSession(task) ? SESSION_STATUSES : FINISHED_STATUSES)];
}

export const rankOf = (t: Task): number => (Number.isFinite(t.rank) ? t.rank : t.number);

export function sortColumn(tasks: Task[]): Task[] {
  return tasks.slice().sort((a, b) => rankOf(a) - rankOf(b) || a.number - b.number);
}

export const byId = (tasks: Task[]): Map<string, Task> => new Map(tasks.map((t) => [t.id, t]));

export const isCancelled = (t: Task): boolean => t.status === 'completed' && t.error === 'cancelled';

export function blockers(task: Task, tasks: Map<string, Task>): Task[] {
  if (!task.dependsOn?.length) return [];
  const out: Task[] = [];
  for (const id of task.dependsOn) {
    const d = tasks.get(id);
    if (d && (!isDone(d.status) || isCancelled(d))) out.push(d);
  }
  return out;
}

export function startable(tasks: Task[]): Task[] {
  const ids = byId(tasks);
  return sortColumn(tasks.filter((t) => isQueued(t.status) && !isSession(t) && !blockers(t, ids).length));
}

export const hearsMessages = (task: Task, terms: { id: string; exited?: boolean }[]): boolean =>
  !!task.termId && terms.some((x) => x.id === task.termId && !x.exited);
