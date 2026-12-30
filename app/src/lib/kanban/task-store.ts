import { errorText } from '../error-text';
import { app } from '../state.svelte';
import type { Task } from '../types';
import { Optimistic } from '../optimistic';

const edits = new Optimistic<Task>();

export function replaceTask(next: Task) {
  app.data = { ...app.data, tasks: app.data.tasks.map((x) => (x.id === next.id ? next : x)) };
}

export async function patchOptimistic(prev: Task, change: Partial<Task>): Promise<boolean> {
  return saveTask(prev, change, () => app.api.patchTask(prev.id, change));
}

export async function saveTask(prev: Task, change: Partial<Task>, save: () => Promise<Task>): Promise<boolean> {
  const now = (): Task | undefined => app.data.tasks.find((x) => x.id === prev.id);
  const cur = now() ?? prev;
  const edit = edits.begin(cur, change);
  replaceTask({ ...cur, ...change });
  try {
    const saved = await save();
    edit.accept(saved);
    replaceTask(saved);
    return true;
  } catch (e) {
    const left = now();
    if (left) replaceTask(edit.undo(left));
    app.notify(errorText(e), 'error');
    return false;
  } finally {
    edit.end();
  }
}
