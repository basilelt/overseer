// @vitest-environment happy-dom
import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import MobileConnect from './MobileConnect.svelte';
import { MockDaemon } from '../../daemon/mock';
import { app } from '../../state.svelte';

describe('deleting a server', () => {
  let comp: Record<string, unknown> | null = null;
  const before = app.client;

  afterEach(() => {
    if (comp) unmount(comp);
    comp = null;
    app.client = before;
    vi.restoreAllMocks();
    document.body.innerHTML = '';
  });

  const buttons = (label: RegExp) => [...document.querySelectorAll('button')].filter((b) => label.test(`${b.getAttribute('aria-label') ?? ''} ${b.textContent ?? ''}`));
  const click = (label: RegExp) => {
    buttons(label)[0].click();
    flushSync();
  };

  async function openFirst(m: MockDaemon) {
    app.client = m;
    comp = mount(MobileConnect, { target: document.body, props: { onclose: () => {} } });
    await vi.waitFor(() => expect(buttons(/Edit server/).length).toBeGreaterThan(1));
    click(/Edit server/);
    click(/Delete server/);
  }

  it('leaves the form when the server is gone although its password stayed', async () => {
    const m = new MockDaemon({ live: false, delayMs: 0 });
    const real = m.deleteHost.bind(m);
    m.deleteHost = async (id) => {
      await real(id);
      throw new Error('The host is removed, but its password stayed');
    };
    const said = vi.spyOn(app, 'notify');
    await openFirst(m);
    const n = (await m.savedHosts()).length;
    click(/Its saved password is removed too/);
    await vi.waitFor(() => expect(buttons(/Edit server/)).toHaveLength(n - 1));
    expect(said).toHaveBeenCalledWith('The host is removed, but its password stayed', 'error');
  });

  it('lists what was stored when saving ends with an error', async () => {
    const m = new MockDaemon({ live: false, delayMs: 0 });
    const real = m.saveHost.bind(m);
    m.saveHost = async (h) => {
      await real(h);
      throw new Error('The host is saved, but its password stayed');
    };
    await openFirst(m);
    const host = document.querySelector<HTMLInputElement>('input[placeholder="workstation.lan"]')!;
    host.value = 'moved.lan';
    host.dispatchEvent(new Event('input', { bubbles: true }));
    document.querySelector('form')!.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }));
    await vi.waitFor(() => expect(document.body.textContent).toContain('its password stayed'));
    click(/Back/);
    await vi.waitFor(() => expect(document.body.textContent).toContain('moved.lan'));
  });

  it('stays on the form when the server could not be deleted', async () => {
    const m = new MockDaemon({ live: false, delayMs: 0 });
    m.deleteHost = () => Promise.reject(new Error('disk full'));
    const said = vi.spyOn(app, 'notify');
    await openFirst(m);
    click(/Its saved password is removed too/);
    await vi.waitFor(() => expect(said).toHaveBeenCalledWith('disk full', 'error'));
    await vi.waitFor(() => expect(buttons(/Delete server/)).toHaveLength(1));
  });
});
