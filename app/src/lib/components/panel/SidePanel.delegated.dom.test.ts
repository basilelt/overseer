// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import { resetAcpKids } from '../../acp/children.svelte';
import { setPresence } from '../../presence';

const acpSessions = vi.fn(async () => [] as object[]);
vi.mock('../../acp/api', () => ({ acpApi: () => ({ acpSessions }) }));

const state = vi.hoisted(() => ({
  data: { tasks: [] as object[], lines: [] as object[], activity: {} as Record<string, object>, terms: [] as object[], usage: null },
  selected: { key: 'line:l1', lineId: 'l1', title: 'x' } as object | null,
}));
vi.mock('../../state.svelte', () => {
  const base: Record<string, unknown> = {
    data: state.data,
    client: { request: async () => null },
    api: new Proxy({}, { get: () => async () => null }),
    agents: [],
    conn: { phase: 'open', target: { kind: 'local' } },
    panelGit: false,
    panelOrder: [],
    onChange: () => () => {},
    open: () => {},
    loadActivity: async () => null,
    notify: () => {},
    notice: () => {},
  };
  const app = new Proxy(base, { get: (t, k) => (k === 'selected' ? state.selected : k in t ? t[k as string] : undefined) });
  return { app };
});

const own = { id: 'own', number: 1, title: 'Root', agent: 'claude', status: 'in_progress', origin: 'user', lineId: 'l1', createdAt: '2026-01-01T00:00:00Z' };
const kid = { id: 'a', number: 2, title: 'Kid', agent: 'codex', status: 'in_progress', origin: 'agent', parentId: 'own', createdAt: '2026-01-01T00:00:01Z' };

let comp: Record<string, unknown> | null = null;

async function open(tasks: object[]) {
  const { app } = await import('../../state.svelte');
  state.data.tasks = tasks;
  state.data.lines = [{ line: { id: 'l1', agent: 'claude', state: 'active' }, project: 'p' }];
  state.data.activity = { l1: { workLog: [], todos: [], editedFiles: [], needsInput: false, lastAssistantText: '' } };
  const { default: SidePanel } = await import('./SidePanel.svelte');
  comp = mount(SidePanel, { target: document.body, props: {} });
  flushSync();
  return app;
}

beforeEach(() => {
  vi.useFakeTimers();
  acpSessions.mockClear();
});
afterEach(() => {
  if (comp) unmount(comp);
  comp = null;
  document.body.innerHTML = '';
  resetAcpKids();
  setPresence({ visible: true, focused: true });
  vi.restoreAllMocks();
  vi.useRealTimers();
});

describe('SidePanel delegated refresh', () => {
  it('loads the delegated ACP sessions once when the session opens and does not poll while nothing runs', async () => {
    await open([own, { ...kid, status: 'completed' }]);
    expect(acpSessions).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(30_000);
    expect(acpSessions).toHaveBeenCalledTimes(1);
  });

  it('polls while a delegated child runs and stops when it ends', async () => {
    await open([own, kid]);
    expect(acpSessions).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(5_000);
    expect(acpSessions.mock.calls.length).toBeGreaterThan(1);
    state.data.tasks = [own, { ...kid, status: 'completed' }];
    flushSync();
    await vi.advanceTimersByTimeAsync(10_000);
    const n = acpSessions.mock.calls.length;
    await vi.advanceTimersByTimeAsync(30_000);
    expect(acpSessions).toHaveBeenCalledTimes(n);
  });

  it('does nothing for a line without a task', async () => {
    await open([]);
    await vi.advanceTimersByTimeAsync(10_000);
    expect(acpSessions).not.toHaveBeenCalled();
  });
});
