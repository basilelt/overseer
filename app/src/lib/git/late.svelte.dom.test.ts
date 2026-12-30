import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { app } from '../state.svelte';
import GitGraphTab from './GitGraphTab.svelte';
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
