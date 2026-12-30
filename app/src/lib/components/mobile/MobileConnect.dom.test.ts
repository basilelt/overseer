import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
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
