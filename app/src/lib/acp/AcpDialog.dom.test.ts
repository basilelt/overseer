import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import AcpDialog from './AcpDialog.svelte';

const sessions = [{ id: 's1', agent: 'goose', name: 'Goose', cwd: '/w', state: 'idle' }];
const agents = [{ id: 'goose', name: 'Goose', installed: true, available: true, install: '' }];

vi.mock('./api', () => ({ acpApi: () => ({ acpSessions: async () => sessions, acpAgents: async () => agents, acpStart: vi.fn(), acpDelete: vi.fn() }) }));
vi.mock('../state.svelte', () => ({ app: { overlayArg: '', data: { lines: [], terms: [] }, projects: [], selected: null, currentWorkspace: null, notify: () => {} } }));

let comp: Record<string, unknown> | null = null;
const labels = () => [...document.body.querySelectorAll('button')].map((b) => b.textContent?.trim() || b.getAttribute('aria-label'));

async function show(mode: 'new' | 'open', onclose = () => {}) {
  comp = mount(AcpDialog, { target: document.body, props: { onclose, mode } });
  await vi.waitFor(() => expect(document.body.querySelector(mode === 'open' ? '[data-session]' : '[data-agent]')).not.toBeNull());
  flushSync();
}

afterEach(() => {
  if (comp) unmount(comp);
  comp = null;
  document.body.innerHTML = '';
});

describe('ACP session dialog', () => {
  it('offers one way to leave the open list, the close button, and no second Cancel', async () => {
    await show('open');
    expect(labels().filter((l) => l === 'Cancel')).toEqual([]);
    expect(document.body.querySelector('footer')).toBeNull();
    expect(labels()).toContain('Close');
  });

  it('closes the open list from the close button', async () => {
    const onclose = vi.fn();
    await show('open', onclose);
    (document.body.querySelector('[aria-label="Close"]') as HTMLElement).click();
    expect(onclose).toHaveBeenCalledOnce();
  });

  it('keeps Cancel and Start in the new-session dialog and Cancel closes it', async () => {
    const onclose = vi.fn();
    await show('new', onclose);
    expect(labels().filter((l) => l === 'Cancel')).toHaveLength(1);
    expect(labels()).toContain('Start session');
    [...document.body.querySelectorAll('footer button')].find((b) => b.textContent?.trim() === 'Cancel')!.dispatchEvent(new MouseEvent('click', { bubbles: true }));
    expect(onclose).toHaveBeenCalledOnce();
  });
});
