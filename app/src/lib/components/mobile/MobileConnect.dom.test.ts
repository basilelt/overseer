import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import { MockDaemon } from '../../daemon/mock';
import { app } from '../../state.svelte';
import MobileConnect from './MobileConnect.svelte';

const HOST = { id: 'h1', label: 'Box', host: 'box.lan', port: 22, user: 'me', auth: 'key', rememberPassword: false };
const button = (name: string) => [...document.body.querySelectorAll('button')].find((b) => (b.getAttribute('aria-label') ?? b.textContent ?? '').trim() === name)!;

let comp: Record<string, unknown> | null = null;

afterEach(() => {
  if (comp) void unmount(comp);
  comp = null;
  document.body.innerHTML = '';
  app.client = null;
  app.conn = { phase: 'idle', target: { kind: 'direct', label: '' } };
  vi.restoreAllMocks();
});

async function remove(connectedTo: string) {
  const deleteHost = vi.fn(async () => []);
  app.client = { kind: 'web', savedHosts: async () => [HOST], deviceKey: async () => ({}), deleteHost } as never;
  app.conn = { phase: 'connected', target: { kind: 'direct', host: connectedTo, label: 'x' } };
  const disconnect = vi.spyOn(app, 'disconnect').mockResolvedValue(undefined);
  comp = mount(MobileConnect, { target: document.body, props: { onclose: () => {} } });
  await vi.waitFor(() => expect(button('Edit server')).toBeTruthy());
  button('Edit server').click();
  flushSync();
  button('Delete server').click();
  flushSync();
  button('Delete Box? Its saved password is removed too.').click();
  await vi.waitFor(() => expect(deleteHost).toHaveBeenCalledWith('h1'));
  return disconnect;
}

describe('editing the server in use', () => {
  it('connects anew with the saved details while it is reconnecting', async () => {
    app.client = { kind: 'web', savedHosts: async () => [{ ...HOST, relay: 'wss://r/ssh' }], deviceKey: async () => ({}), saveHost: async (h: unknown) => [h] } as never;
    app.conn = { phase: 'connected', target: { kind: 'direct', host: 'h1', label: 'Box' } };
    const connect = vi.spyOn(app, 'connect').mockResolvedValue(undefined);
    comp = mount(MobileConnect, { target: document.body, props: { onclose: () => {} } });
    await vi.waitFor(() => expect(button('Edit server')).toBeTruthy());
    app.conn = { phase: 'reconnecting', target: { kind: 'direct', host: 'h1', label: 'Box' }, attempt: 3 };
    button('Edit server').click();
    flushSync();
    button('Save and connect').click();
    await vi.waitFor(() => expect(connect).toHaveBeenCalledWith(expect.objectContaining({ host: 'h1' })));
  });
});

describe('deleting a saved server', () => {
  it('disconnects from it first when it is the one in use', async () => {
    expect(await remove('h1')).toHaveBeenCalledTimes(1);
  });

  it('leaves the connection to another server alone', async () => {
    expect(await remove('h2')).not.toHaveBeenCalled();
  });
});

describe('a server the keystore answers with an error', () => {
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

describe('what the keystore of the phone keeps', () => {
  it('is shown until a later look finds it gone', async () => {
    const m = new MockDaemon({ live: false, delayMs: 0 });
    m.keystore = { passwords: ['ana@lab:22'], oldKey: true, previousError: 'not a key' };
    app.client = m;
    comp = mount(MobileConnect, { target: document.body, props: { onclose: () => {} } });
    const lines = () => [...document.querySelectorAll('.kept')].map((e) => e.textContent ?? '');
    await vi.waitFor(() => expect(lines()).toHaveLength(3));
    expect(lines()[0]).toContain('ana@lab:22');
    expect(lines()[1]).toContain('old device key');
    expect(lines()[2]).toContain('previous device key cannot be read');
    const press = (label: RegExp) => {
      [...document.querySelectorAll('button')].filter((b) => label.test(`${b.getAttribute('aria-label') ?? ''} ${b.textContent ?? ''}`))[0].click();
      flushSync();
    };
    press(/Device key/);
    m.keystore = { passwords: ['ana@lab:22'], oldKey: false };
    press(/^Back/);
    await vi.waitFor(() => expect(lines()).toHaveLength(1));
    m.keystore = { passwords: [], oldKey: false };
    press(/Edit server/);
    press(/Delete server/);
    press(/Its saved password is removed too/);
    await vi.waitFor(() => expect(document.querySelector('.hosts')).not.toBeNull());
    await vi.waitFor(() => expect(lines()).toEqual([]));
  });
});
