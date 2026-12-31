import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { app } from '../state.svelte';
import GitGraphTab from './GitGraphTab.svelte';
import { Scm } from './scm.svelte';
import SourceControl from './SourceControl.svelte';
import { Places } from './wiring.svelte';
import type { ReviewTarget } from '../review/types';
import { deferred, type Deferred } from '../../test/deferred';

const initial = { ...app };
let stop = () => {};

beforeEach(() => {
  Object.assign(app, initial);
  localStorage.clear();
  vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(null);
});

afterEach(() => {
  stop();
  stop = () => {};
  Object.assign(app, initial);
  document.body.replaceChildren();
  vi.restoreAllMocks();
});

const page = (project: string) => ({
  project, head: { branch: 'main', sha: 'a'.repeat(40) }, base: 'main', refs: [], overlays: [],
  commits: [{ sha: 'a'.repeat(40), parents: [], author: 'A', email: 'a@example.com', at: '2026-01-01T00:00:00Z', subject: `commit of ${project}` }],
});

it('shows the project chosen last, whatever order the graphs arrive in', async () => {
  const waiting: Record<string, Deferred<unknown>> = {};
  app.client = {
    request: vi.fn((_m: string, p: string) => {
      const q = decodeURIComponent(p);
      if (!q.startsWith('/v1/git/graph') && !q.includes('/graph?')) return Promise.reject(new Error('not now'));
      return (waiting[q.includes('/old') ? 'old' : 'new'] = deferred()).promise;
    }),
  } as never;
  const props = $state({ projectPath: '/old' });
  const view = mount(GitGraphTab, { target: document.body, props });
  stop = () => void unmount(view);
  flushSync();
  props.projectPath = '/new';
  flushSync();
  waiting.new.resolve(page('/new'));
  await vi.waitFor(() => {
    flushSync();
    expect(document.body.textContent).toContain('commit of /new');
  });
  waiting.old.reject(new Error('old failure'));
  await waiting.old.promise.catch(() => {});
  await Promise.resolve();
  flushSync();
  expect(document.body.textContent).toContain('commit of /new');
  expect(document.body.textContent).not.toContain('old failure');
});

it('shows the worktrees of a busy session, and never those of the one before', async () => {
  const answers: Deferred<unknown>[] = [];
  app.client = {
    request: vi.fn(() => {
      const d = deferred<unknown>();
      answers.push(d);
      return d.promise;
    }),
  } as never;
  const box = $state<{ at: ReviewTarget }>({ at: { lineId: 'one' } });
  let places!: Places;
  stop = $effect.root(() => {
    places = new Places(new Scm(() => null, () => {}), () => box.at);
  });
  const related = (path: string) => ({ worktree: path, project: path, worktrees: [] });
  const answer = async (i: number, path: string) => {
    answers[i].resolve(related(path));
    for (let n = 0; n < 5; n++) await Promise.resolve();
    return (places.related as { project?: string } | null)?.project;
  };
  flushSync();
  box.at = { lineId: 'one' };
  flushSync();
  expect(await answer(0, '/first')).toBe('/first');
  expect(await answer(1, '/second')).toBe('/second');
  box.at = { lineId: 'one' };
  flushSync();
  box.at = { lineId: 'two' };
  flushSync();
  expect(await answer(2, '/first')).not.toBe('/first');
  expect(await answer(3, '/two')).toBe('/two');
});

it('keeps a commit message typed while a commit is running, and clears one that was sent', async () => {
  const answers: Deferred<unknown>[] = [];
  const scm = new Scm(() => null, () => {});
  scm.status = {
    worktree: '/w', project: '/p', branch: 'x', head: 'abc', upstream: null, base: null, ahead: 0, behind: 0, staged: [{ path: 'a', status: 'M' }],
    changes: [], conflicts: [], outgoing: [], incoming: [], stashes: 0, branches: [], submodules: [], operation: null,
  } as never;
  vi.spyOn(scm, 'connection').mockImplementation(() => {});
  vi.spyOn(app, 'notify').mockImplementation(() => {});
  vi.spyOn(scm, 'commit').mockImplementation(() => {
    const d = deferred<unknown>();
    answers.push(d);
    return d.promise as never;
  });
  const view = mount(SourceControl, { target: document.body, props: { scm, filesOnly: false } });
  stop = () => void unmount(view);
  flushSync();
  const area = document.querySelector('textarea')!;
  const type = (text: string) => {
    area.value = text;
    area.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();
  };
  const send = () => area.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', ctrlKey: true, bubbles: true, cancelable: true }));
  const answer = async (i: number) => {
    answers[i].resolve({ commit: 'abcdef1' });
    for (let n = 0; n < 5; n++) await Promise.resolve();
    flushSync();
  };
  type('first');
  send();
  type('second');
  await answer(0);
  expect(area.value).toBe('second');
  send();
  await answer(1);
  expect(area.value).toBe('');
});
