import { errorText } from '../error-text';
import { app } from '../state.svelte';
import type { Task } from '../types';
import { undoPatch } from '../undo-patch';

export function replaceTask(next: Task) {
  app.data = { ...app.data, tasks: app.data.tasks.map((x) => (x.id === next.id ? next : x)) };
}

export async function patchOptimistic(prev: Task, change: Partial<Task>): Promise<boolean> {
  const now = (): Task | undefined => app.data.tasks.find((x) => x.id === prev.id);
  replaceTask({ ...(now() ?? prev), ...change });
  try {
    replaceTask(await app.api.patchTask(prev.id, change));
    return true;
  } catch (e) {
    const cur = now();
    if (cur) replaceTask(undoPatch(cur, prev, change));
    app.notify(errorText(e), 'error');
    return false;
  }
}
