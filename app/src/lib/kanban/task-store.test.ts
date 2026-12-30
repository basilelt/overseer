import { afterEach, describe, expect, it, vi } from 'vitest';
import { app } from '../state.svelte';
import type { Task } from '../types';
import { patchOptimistic, replaceTask, saveTask } from './task-store';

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

  it('keeps what an event changed while a failing change was under way', async () => {
    let fail!: (e: Error) => void;
    seed(() => new Promise((_, r) => (fail = r)));
    const result = patchOptimistic(app.data.tasks[0], { title: 'draft' });
    replaceTask({ ...task('a', 'one'), status: 'in_testing' } as Task);
    expect(app.data.tasks[0]).toMatchObject({ title: 'draft', status: 'in_testing' });
    fail(new Error('offline'));
    await result;
    expect(app.data.tasks[0]).toMatchObject({ title: 'one', status: 'in_testing' });
  });

  it('does not bring back a task deleted meanwhile', async () => {
    let fail!: (e: Error) => void;
    seed(() => new Promise((_, r) => (fail = r)));
    const result = patchOptimistic(app.data.tasks[0], { title: 'draft' });
    app.data = { ...app.data, tasks: app.data.tasks.slice(1) };
    fail(new Error('offline'));
    await result;
    expect(titles()).toEqual(['two']);
  });

  it('puts a card back in its column without undoing what an event changed', async () => {
    seed(() => Promise.reject(new Error('unused')));
    const was = app.data.tasks[0].status;
    const ok = await saveTask(app.data.tasks[0], { status: 'completed' }, async () => {
      expect(app.data.tasks[0].status).toBe('completed');
      replaceTask({ ...task('a', 'renamed'), status: was });
      throw new Error('offline');
    });
    expect(ok).toBe(false);
    expect(app.data.tasks[0]).toMatchObject({ title: 'renamed', status: was });
  });
});
