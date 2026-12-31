import { beforeEach, describe, expect, it, vi } from 'vitest';

const h = vi.hoisted(() => ({ app: { view: 'tasks', selectedKey: '', open: vi.fn() }, ui: { tab: 'tasks' }, phone: false, opened: [] as string[] }));
vi.mock('../state.svelte', () => ({ app: h.app }));
vi.mock('../mobile/ui.svelte', () => ({ isPhone: () => h.phone, ui: h.ui }));
vi.mock('../tabs/tabs', () => ({ newTabKey: (kind: string, id: string) => `${kind}:${id}` }));
vi.mock('../workspace/workspace.svelte', () => ({
  openInFocused: (_l: unknown, key: string) => (h.opened.push(key), _l),
  update: (f: (l: unknown) => unknown) => f({}),
}));

describe('openAcpTab', () => {
  beforeEach(() => {
    h.opened.length = 0;
    h.ui.tab = 'tasks';
    h.phone = false;
  });

  it('opens the session in the focused pane and selects it', async () => {
    const { openAcpTab } = await import('./open');
    openAcpTab('s1');
    expect(h.opened).toEqual(['acp:s1']);
    expect(h.app.selectedKey).toBe('acp:s1');
    expect(h.app.view).toBe('agents');
    expect(h.ui.tab).toBe('tasks');
  });

  it('also switches the phone to the agents tab', async () => {
    const { openAcpTab } = await import('./open');
    h.phone = true;
    openAcpTab('s2');
    expect(h.ui.tab).toBe('agents');
    h.phone = false;
  });
});

describe('openDelegated', () => {
  beforeEach(() => (h.opened.length = 0));

  it('opens the task or the session behind a delegated row', async () => {
    const { openDelegated } = await import('./open');
    expect(openDelegated('task:tk_1')).toBe(true);
    expect(h.app.open).toHaveBeenCalledWith('taskDetail', 'tk_1');
    expect(openDelegated('acp:01X')).toBe(true);
    expect(h.opened).toEqual(['acp:01X']);
  });

  it('leaves the ids of the agent\'s own subagents to the transcript', async () => {
    const { openDelegated } = await import('./open');
    expect(openDelegated('toolu_01')).toBe(false);
    expect(h.opened).toEqual([]);
  });
});
