import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { app } from '../state.svelte';
import { gt } from './strings';
import WorktreesPanel from './WorktreesPanel.svelte';

const initial = { ...app };
let stop = () => {};

const tree = (over: object) => ({
  id: '/w/a', path: '/w/a', project: '/p', branch: 'task/1-a', head: 'a'.repeat(40), kind: 'managed', base: 'main', state: 'idle',
  dirty: false, changes: 0, ahead: 0, behind: 0, merged: true, pushed: true, unpushed: 0, lines: [], termIds: [], sizeBytes: null, ...over,
});

beforeEach(() => {
  Object.assign(app, initial);
  localStorage.clear();
});

afterEach(() => {
  stop();
  stop = () => {};
  Object.assign(app, initial);
  document.body.replaceChildren();
});

async function show(over: object) {
  const list = { project: '/p', store: '/w', base: 'main', worktrees: [tree(over)], orphans: [] };
  app.client = { request: vi.fn(async () => list) } as never;
  const view = mount(WorktreesPanel, { target: document.body, props: { projectPath: '/p' } });
  stop = () => void unmount(view);
  await vi.waitFor(() => {
    flushSync();
    expect(document.body.textContent).toContain('task/1-a');
  });
  return document.body.textContent ?? '';
}

it('offers the bulk cleanup for a merged worktree known to be clean', async () => {
  expect(await show({})).toContain(gt('cleanupUnused', { n: 1 }));
  expect(document.querySelector('.dirty')?.textContent).toBe(gt('clean'));
});

it('shows a worktree git gave no answer about as unknown, never as clean or unused', async () => {
  await show({ dirty: null, changes: null, ahead: null, behind: null, unpushed: null, merged: false });
  expect(document.querySelector('.dirty')?.textContent).toBe('?');
  expect(document.body.textContent).toContain('↑?');
  expect(document.body.textContent).toContain('↓?');
  expect(document.body.textContent).toContain(gt('unpushed', { n: '?' }));
  expect(document.body.textContent).toContain(gt('cleanupUnused', { n: 0 }));
});

it('shows what the main checkout is ahead or behind as unknown too', async () => {
  await show({ kind: 'main', ahead: null, behind: null });
  expect(document.querySelector('.sync')?.textContent).toContain('↑? ↓?');
});
