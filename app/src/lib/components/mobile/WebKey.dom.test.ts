// @vitest-environment happy-dom
import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import WebKey from './WebKey.svelte';
import { WebKeyModel } from '../../web/web-key.svelte';
import { app } from '../../state.svelte';
import type { DaemonClient } from '../../daemon/client';
import type { DeviceKey } from '../../types';

vi.mock('../../state.svelte', () => ({ app: { client: null as unknown, notify: () => {} } }));

const key = (publicKey: string): DeviceKey => ({ publicKey, fingerprint: 'SHA256:abc', installCommand: `echo ${publicKey} >> ~/.ssh/authorized_keys`, kind: 'ed25519', weak: false, keys: [], previous: [], hosts: [] });

function rig(over: Partial<Record<'deviceKey' | 'newDeviceKey' | 'importDeviceKey', unknown>> = {}) {
  const client = {
    deviceKey: vi.fn(async () => key('ssh-ed25519 AAAA1 overseer-web')),
    newDeviceKey: vi.fn(async () => key('ssh-ed25519 AAAA2 overseer-web')),
    importDeviceKey: vi.fn(async () => key('ssh-ed25519 AAAA3 imported')),
    copyText: vi.fn(async () => {}),
    ...over,
  };
  const model = new WebKeyModel(() => client as unknown as DaemonClient, (r) => `err:${r}`);
  app.client = client as unknown as DaemonClient;
  return { client, model };
}

describe('WebKey in a DOM', () => {
  let comp: Record<string, unknown> | null = null;
  afterEach(() => {
    if (comp) unmount(comp);
    comp = null;
    app.client = null;
    document.body.innerHTML = '';
  });

  const open = async (model: WebKeyModel) => {
    comp = mount(WebKey, { target: document.body, props: { model } });
    await vi.waitFor(() => expect(document.querySelector('code.public')).not.toBeNull());
  };
  const button = (label: RegExp) => [...document.querySelectorAll('button')].find((b) => label.test(b.textContent ?? ''))!;
  const click = (label: RegExp) => {
    button(label).click();
    flushSync();
  };

  it('loads the key on mount and shows its fingerprint and public key', async () => {
    const { client, model } = rig();
    await open(model);
    expect(client.deviceKey).toHaveBeenCalledOnce();
    expect(document.body.textContent).toContain('SHA256:abc');
    expect(document.body.textContent).toContain('AAAA1');
  });

  it('copies the install command with the copy button', async () => {
    const { client, model } = rig();
    await open(model);
    click(/Copy install command/);
    await vi.waitFor(() => expect(client.copyText).toHaveBeenCalledWith(expect.stringContaining('authorized_keys')));
  });

  it('needs two clicks to replace the key, then shows the new one', async () => {
    const { client, model } = rig();
    await open(model);
    click(/Create a new key/);
    expect(client.newDeviceKey).not.toHaveBeenCalled();
    expect(document.body.textContent).toContain('Replace the key of this browser?');
    click(/Replace the key/);
    await vi.waitFor(() => expect(document.body.textContent).toContain('AAAA2'));
    expect(client.newDeviceKey).toHaveBeenCalledWith('ed25519');
  });

  it('opens the import form, keeps the button off until text is pasted, and imports', async () => {
    const { client, model } = rig();
    await open(model);
    click(/Import a key/);
    const area = document.querySelector('textarea')!;
    const go = button(/Import key/) as HTMLButtonElement;
    expect(go.disabled).toBe(true);
    area.value = 'PEM';
    area.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();
    expect(go.disabled).toBe(false);
    go.click();
    await vi.waitFor(() => expect(document.body.textContent).toContain('AAAA3'));
    expect(client.importDeviceKey).toHaveBeenCalledWith('PEM');
    expect(document.querySelector('textarea')).toBeNull();
  });

  it('shows a rejected import once, in the form, and keeps it open', async () => {
    const { model } = rig({ importDeviceKey: vi.fn(async () => Promise.reject(new Error('not an openssh key'))) });
    await open(model);
    click(/Import a key/);
    model.pem = 'x';
    flushSync();
    click(/Import key/);
    await vi.waitFor(() => expect(document.querySelectorAll('[role="alert"]')).toHaveLength(1));
    expect(document.querySelector('textarea')).not.toBeNull();
  });
});
