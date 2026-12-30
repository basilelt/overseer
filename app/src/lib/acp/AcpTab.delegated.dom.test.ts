// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import AcpTab from './AcpTab.svelte';
import { acpFeed, resetAcpFeeds } from './acp.svelte';
import { resetAcpKids } from './children.svelte';
import { EMPTY_VIEW, reduce } from './reduce';
import { setPresence } from '../presence';
import type { AcpSession } from './types';

const acpSessions = vi.fn(async () => [] as object[]);
vi.mock('./api', () => ({ acpApi: () => ({ acpSessions }) }));

const data = vi.hoisted(() => ({ tasks: [] as object[] }));
vi.mock('../state.svelte', () => ({ app: { api: null, client: {}, data, conn: { phase: 'open' }, notify: () => {}, notice: () => {} } }));

const tab = { key: 'acp:s1', kind: 'acp', arg: 's1' } as never;
const session: AcpSession = { id: 's1', agent: 'goose', name: 'Goose', cwd: '/w', state: 'ready' };
const kid = { id: 'k', number: 2, title: 'Kid', agent: 'codex', status: 'in_progress', origin: 'agent', parentId: 's1', createdAt: '2026-01-01T00:00:00Z' };

let comp: Record<string, unknown> | null = null;

function open() {
  const f = acpFeed('s1', () => ({ acpEvents: () => new Promise(() => {}), acpSession: () => new Promise(() => {}) }) as never);
  f.session = session;
  f.view = reduce(EMPTY_VIEW, []);
  f.loaded = true;
  f.synced = true;
  f.activityAt = Date.now();
  comp = mount(AcpTab, { target: document.body, props: { tabKey: 'acp:s1', tab, focused: true } });
  flushSync();
}

beforeEach(() => {
  vi.useFakeTimers();
  acpSessions.mockClear();
  data.tasks = [];
});
afterEach(() => {
  if (comp) unmount(comp);
  comp = null;
  document.body.innerHTML = '';
  resetAcpFeeds();
  resetAcpKids();
  setPresence({ visible: true, focused: true });
  vi.useRealTimers();
});

describe('ACP tab delegated refresh', () => {
  it('loads the delegated sessions once on open and does not poll while nothing runs', async () => {
    open();
    expect(acpSessions).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(30_000);
    expect(acpSessions).toHaveBeenCalledTimes(1);
  });

  it('polls while a delegated task runs and stops when it ends', async () => {
    data.tasks = [kid];
    open();
    await vi.advanceTimersByTimeAsync(6_000);
    expect(acpSessions.mock.calls.length).toBeGreaterThan(1);
    unmount(comp!);
    comp = null;
    const n = acpSessions.mock.calls.length;
    await vi.advanceTimersByTimeAsync(30_000);
    expect(acpSessions.mock.calls.length).toBeLessThanOrEqual(n + 1);
  });
});
