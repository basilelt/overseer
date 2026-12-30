// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import { resetAcpKids } from '../../acp/children.svelte';
import { setPresence } from '../../presence';

const acpSessions = vi.fn(async () => [] as object[]);
vi.mock('../../acp/api', () => ({ acpApi: () => ({ acpSessions }) }));

const own = { id: 'own', number: 1, title: 'Root', agent: 'claude', status: 'in_progress', origin: 'user', lineId: 'l1', createdAt: '2026-01-01T00:00:00Z' };
const kid = { id: 'a', number: 2, title: 'Kid', agent: 'codex', status: 'in_progress', origin: 'agent', parentId: 'own', createdAt: '2026-01-01T00:00:01Z' };

let comp: Record<string, unknown> | null = null;

async function open(tasks: object[]) {
  const { app } = await import('../../state.svelte');
  app.data.tasks = tasks as never;
  app.data.lines = [{ line: { id: 'l1', agent: 'claude', state: 'active' }, project: 'p' }] as never;
  app.data.activity = { l1: { workLog: [], todos: [], editedFiles: [], needsInput: false, lastAssistantText: '' } } as never;
  app.client = { request: async () => null } as never;
  vi.spyOn(app, 'selected', 'get').mockReturnValue({ key: 'line:l1', lineId: 'l1', title: 'x' } as never);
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
    const app = await open([own, kid]);
    expect(acpSessions).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(5_000);
    expect(acpSessions.mock.calls.length).toBeGreaterThan(1);
    app.data.tasks = [own, { ...kid, status: 'completed' }] as never;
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
