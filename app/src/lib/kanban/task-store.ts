import { errorText } from '../error-text';
import { app } from '../state.svelte';
import type { Task } from '../types';

export function replaceTask(next: Task) {
  app.data = { ...app.data, tasks: app.edits.tasks.over(app.data.tasks.map((x) => (x.id === next.id ? next : x))) };
}

export async function patchOptimistic(prev: Task, change: Partial<Task>): Promise<boolean> {
  return saveTask(prev, change, () => app.api.patchTask(prev.id, change));
}

export async function saveTask(prev: Task, change: Partial<Task>, send: (accept: (row: Task) => void) => Promise<Task>): Promise<boolean> {
  try {
    await app.edits.tasks.save(prev.id, change, send);
    return true;
  } catch (e) {
    app.notify(errorText(e), 'error');
    return false;
  }
}
