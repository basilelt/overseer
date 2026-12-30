import { describe, expect, it, vi } from 'vitest';
import type { DaemonClient } from '../daemon/client';
import type { DeviceKey } from '../types';
import { KeyImportError } from './ssh/keys';
import { WebKeyModel } from './web-key.svelte';

const key = (fingerprint: string): DeviceKey => ({ publicKey: `ssh-ed25519 ${fingerprint}`, fingerprint, installCommand: 'echo', kind: 'ed25519', weak: false, keys: [], previous: [], hosts: [] });

function rig(over: Partial<Record<'deviceKey' | 'newDeviceKey' | 'importDeviceKey', (...a: never[]) => Promise<DeviceKey>>> = {}) {
  const client = {
    deviceKey: vi.fn(async () => key('SHA256:one')),
    newDeviceKey: vi.fn(async () => key('SHA256:two')),
    importDeviceKey: vi.fn(async (_pem: string) => key('SHA256:imported')),
    ...over,
  };
  const model = new WebKeyModel(() => client as unknown as DaemonClient, (r) => `reason:${r}`);
  return { client, model };
}

describe('WebKeyModel', () => {
  it('loads the key of this browser', async () => {
    const { model } = rig();
    await model.load();
    expect(model.key?.fingerprint).toBe('SHA256:one');
    expect(model.error).toBeNull();
  });

  it('shows the error when the key cannot be loaded and keeps what it had', async () => {
    const { model } = rig({ deviceKey: async () => Promise.reject(new Error('IndexedDB blocked')) });
    model.key = key('SHA256:kept');
    await model.load();
    expect(model.error).toBe('IndexedDB blocked');
    expect(model.key.fingerprint).toBe('SHA256:kept');
  });

  it('does nothing without a client', async () => {
    const model = new WebKeyModel(() => null, () => '');
    await model.load();
    await model.renew();
    await model.renew();
    expect(model.key).toBeNull();
    expect(model.error).toBeNull();
  });

  it('asks twice before replacing the key', async () => {
    const { model, client } = rig();
    await model.renew();
    expect(model.armed).toBe(true);
    expect(client.newDeviceKey).not.toHaveBeenCalled();
    await model.renew();
    expect(model.armed).toBe(false);
    expect(client.newDeviceKey).toHaveBeenCalledWith('ed25519');
    expect(model.key?.fingerprint).toBe('SHA256:two');
  });

  it('imports a key, then clears the box and closes the form', async () => {
    const { model, client } = rig();
    model.importing = true;
    model.pem = '-----BEGIN OPENSSH PRIVATE KEY-----';
    await model.doImport();
    expect(client.importDeviceKey).toHaveBeenCalledWith('-----BEGIN OPENSSH PRIVATE KEY-----');
    expect(model.key?.fingerprint).toBe('SHA256:imported');
    expect(model.pem).toBe('');
    expect(model.importing).toBe(false);
  });

  it.each(['encrypted', 'unsupported', 'invalid'] as const)('rejects a %s key with its own message and keeps the form open with the text', async (reason) => {
    const { model } = rig({ importDeviceKey: async () => Promise.reject(new KeyImportError(reason, 'raw english')) });
    model.importing = true;
    model.pem = 'junk';
    await model.doImport();
    expect(model.error).toBe(`reason:${reason}`);
    expect(model.pem).toBe('junk');
    expect(model.importing).toBe(true);
  });

  it('shows an unexpected import failure as it is', async () => {
    const { model } = rig({ importDeviceKey: async () => Promise.reject(new Error('disk full')) });
    model.importing = true;
    model.pem = 'x';
    await model.doImport();
    expect(model.error).toBe('disk full');
  });

  it('clears an earlier error on the next attempt', async () => {
    const { model } = rig();
    model.error = 'old';
    await model.load();
    expect(model.error).toBeNull();
  });
});
