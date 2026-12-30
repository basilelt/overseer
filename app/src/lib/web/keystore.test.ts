import { describe, expect, it } from 'vitest';
import { KEY_COMMENT, KeyStore, installCommand } from './keystore';
import { memoryKV } from './store';

describe('KeyStore', () => {
  it('creates a key once and keeps it', async () => {
    const kv = memoryKV();
    const a = await new KeyStore(kv).ensure();
    const b = await new KeyStore(kv).ensure();
    expect(b.publicKeyBlob).toEqual(a.publicKeyBlob);
    const s = new KeyStore(kv);
    expect(await s.ensure()).toBe(await s.ensure());
  });

  it('replaces the key', async () => {
    const s = new KeyStore(memoryKV());
    const a = await s.ensure();
    const b = await s.replace();
    expect(b.publicKeyBlob).not.toEqual(a.publicKeyBlob);
    expect((await s.current())!.publicKeyBlob).toEqual(b.publicKeyBlob);
    expect(await s.ensure()).toBe(b);
  });

  it('describes the key as an authorized_keys line with a fingerprint and install command', async () => {
    const s = new KeyStore(memoryKV());
    const d = await s.describe(await s.ensure());
    expect(d.publicKey).toMatch(new RegExp(`^(ssh-ed25519|ecdsa-sha2-nistp256) \\S+ ${KEY_COMMENT}$`));
    expect(d.fingerprint).toMatch(/^SHA256:/);
    expect(d.keys).toHaveLength(1);
    expect(d.weak).toBe(false);
    expect(d.installCommand).toBe(installCommand(d.publicKey));
    expect(d.installCommand).toContain('>> ~/.ssh/authorized_keys');
  });

  it('refuses to import something that is not a private key', async () => {
    await expect(new KeyStore(memoryKV()).import('hello')).rejects.toThrow();
  });

  it('signs with the stored key', async () => {
    const s = new KeyStore(memoryKV());
    const k = s.signing(await s.ensure());
    expect((await k.sign(Uint8Array.of(1, 2, 3))).length).toBeGreaterThan(40);
  });

  it('does not cache a failed load', async () => {
    let fail = true;
    const kv = memoryKV();
    const flaky = { ...kv, get: async <T,>(sec: 'meta' | 'keys' | 'known', key: string) => (fail ? Promise.reject(new Error('idb down')) : kv.get<T>(sec, key)) };
    const s = new KeyStore(flaky);
    await expect(s.ensure()).rejects.toThrow('idb down');
    fail = false;
    expect(await s.ensure()).toBeTruthy();
  });
});
