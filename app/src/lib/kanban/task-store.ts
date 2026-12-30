import { errorText } from '../error-text';
import { app } from '../state.svelte';
import type { Task } from '../types';

export function replaceTask(next: Task) {
  app.data = { ...app.data, tasks: app.data.tasks.map((x) => (x.id === next.id ? next : x)) };
}

export async function patchOptimistic(prev: Task, change: Partial<Task>): Promise<boolean> {
  replaceTask({ ...prev, ...change });
  try {
    replaceTask(await app.api.patchTask(prev.id, change));
    return true;
  } catch (e) {
    replaceTask(prev);
    app.notify(errorText(e), 'error');
    return false;
  }
}
