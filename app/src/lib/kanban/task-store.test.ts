import { afterEach, describe, expect, it, vi } from 'vitest';
import { app } from '../state.svelte';
import type { Task } from '../types';
import { patchOptimistic, replaceTask } from './task-store';

const task = (id: string, title: string) => ({ id, title }) as unknown as Task;
const data = app.data;
const titles = () => app.data.tasks.map((t) => t.title);

function seed(patchTask: (id: string, patch: Partial<Task>) => Promise<Task>) {
  app.data = { ...app.data, tasks: [task('a', 'one'), task('b', 'two')] };
  vi.spyOn(app, 'api', 'get').mockReturnValue({ patchTask } as unknown as typeof app.api);
  return vi.spyOn(app, 'notify').mockImplementation(() => {});
}

afterEach(() => {
  vi.restoreAllMocks();
  app.data = data;
});

describe('task store', () => {
  it('replaces the task with the same id only', () => {
    seed(vi.fn());
    replaceTask(task('b', 'new'));
    expect(titles()).toEqual(['one', 'new']);
  });

  it("shows the change at once, then the daemon's task", async () => {
    let done!: (t: Task) => void;
    const patchTask = vi.fn(() => new Promise<Task>((r) => (done = r)));
    seed(patchTask);
    const result = patchOptimistic(app.data.tasks[0], { title: 'draft' });
    expect(titles()).toEqual(['draft', 'two']);
    expect(patchTask).toHaveBeenCalledWith('a', { title: 'draft' });
    done(task('a', 'saved'));
    expect(await result).toBe(true);
    expect(titles()).toEqual(['saved', 'two']);
  });

  it('rolls back and reports a failure', async () => {
    const notify = seed(() => Promise.reject(new Error('offline')));
    expect(await patchOptimistic(app.data.tasks[0], { title: 'draft' })).toBe(false);
    expect(titles()).toEqual(['one', 'two']);
    expect(notify).toHaveBeenCalledWith('offline', 'error');
  });
});
