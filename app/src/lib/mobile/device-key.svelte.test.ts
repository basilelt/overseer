import { describe, expect, it } from 'vitest';
import { DEFAULT_KIND, DeviceKeyModel, KEY_KINDS, kindLabel } from './device-key.svelte';
import { MockDaemon } from '../daemon/mock';
import type { DaemonClient } from '../daemon/client';

const model = (c: Partial<DaemonClient> | null = new MockDaemon()) => new DeviceKeyModel(() => c as DaemonClient | null);

describe('kindLabel', () => {
  it('names every offered type and falls back to the raw kind', () => {
    expect(KEY_KINDS.map(kindLabel)).toEqual(['RSA 3072', 'RSA 4096', 'ECDSA P-384', 'Ed25519']);
    expect(kindLabel('ecdsa-p256')).toBe('ECDSA P-256');
    expect(kindLabel('ecdsa-p521')).toBe('ECDSA P-521');
    expect(kindLabel('ml-dsa')).toBe('ml-dsa');
  });
});

describe('DeviceKeyModel', () => {
  it('loads the key', async () => {
    const m = model();
    await m.load();
    expect(m.key?.kind).toBe('ed25519');
    expect(m.error).toBeNull();
  });

  it('shows the load error', async () => {
    const m = model({ deviceKey: () => Promise.reject(new Error('keystore locked')) });
    await m.load();
    expect(m.error).toBe('keystore locked');
    expect(m.key).toBeNull();
  });

  it('stays empty with no client', async () => {
    const m = model(null);
    await m.load();
    await m.generate();
    await m.generate();
    await m.forgetPrevious();
    expect(m.key).toBeNull();
  });

  it('defaults to RSA 3072 and needs a second tap to generate', async () => {
    const m = model();
    await m.load();
    m.start();
    expect(m.open).toBe(true);
    expect(m.kind).toBe(DEFAULT_KIND);
    await m.generate();
    expect(m.armed).toBe(true);
    expect(m.key?.kind).toBe('ed25519');
    await m.generate();
    expect(m.armed).toBe(false);
    expect(m.open).toBe(false);
    expect(m.key).toMatchObject({ kind: 'rsa-3072', weak: false });
    expect(m.key?.previous?.kind).toBe('ed25519');
  });

  it('generates the picked type and disarms when the pick changes', async () => {
    const m = model();
    await m.load();
    m.start();
    await m.generate();
    m.pick('ecdsa-p384');
    expect(m.armed).toBe(false);
    await m.generate();
    await m.generate();
    expect(m.key?.kind).toBe('ecdsa-p384');
  });

  it('cancels without generating', async () => {
    const m = model();
    await m.load();
    m.start();
    await m.generate();
    m.cancel();
    expect(m).toMatchObject({ armed: false, open: false });
    expect(m.key?.kind).toBe('ed25519');
  });

  it('is busy while the key is made, ignores taps and cancel meanwhile', async () => {
    let done!: (k: unknown) => void;
    let calls = 0;
    const m = model({ newDeviceKey: () => (calls++, new Promise((r) => (done = r))) as never });
    m.start();
    await m.generate();
    const pending = m.generate();
    expect(m.busy).toBe(true);
    await m.generate();
    m.cancel();
    expect(m.open).toBe(true);
    done({ kind: 'rsa-3072' });
    await pending;
    expect(calls).toBe(1);
    expect(m).toMatchObject({ busy: false, open: false });
    expect(m.key?.kind).toBe('rsa-3072');
  });

  it('shows a generate error inline, keeps the section open and the old key', async () => {
    const m = model();
    await m.load();
    m.pick('ecdsa-p256');
    m.start();
    await m.generate();
    await m.generate();
    expect(m.error).toBe('unknown key type: ecdsa-p256');
    expect(m.open).toBe(true);
    expect(m.busy).toBe(false);
    expect(m.key?.kind).toBe('ed25519');
    m.start();
    expect(m.error).toBeNull();
  });

  it('forgets the previous key', async () => {
    const m = model();
    await m.load();
    m.start();
    await m.generate();
    await m.generate();
    expect(m.key?.previous).not.toBeNull();
    await m.forgetPrevious();
    expect(m.key?.previous).toBeNull();
    expect(m.key?.kind).toBe('rsa-3072');
  });

  it('shows a forget error and keeps the previous key', async () => {
    const m = model();
    await m.load();
    m.start();
    await m.generate();
    await m.generate();
    const c = new DeviceKeyModel(() => ({ forgetPreviousDeviceKey: () => Promise.reject('disk full') }) as never);
    c.key = m.key;
    await c.forgetPrevious();
    expect(c.error).toBe('disk full');
    expect(c.key?.previous).not.toBeNull();
  });
});
