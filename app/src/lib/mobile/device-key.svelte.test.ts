import { describe, expect, it, vi } from 'vitest';
import { COLLAPSE_OVER, DEFAULT_KIND, DeviceKeyModel, KEY_KINDS, isMldsa, kindLabel, shortKey } from './device-key.svelte';
import { MockDaemon } from '../daemon/mock';
import type { DaemonClient } from '../daemon/client';

const model = (c: Partial<DaemonClient> | null = new MockDaemon()) => new DeviceKeyModel(() => c as DaemonClient | null);

describe('kindLabel', () => {
  it('names every offered type and falls back to the raw kind', () => {
    expect(KEY_KINDS.map(kindLabel)).toEqual(['ML-DSA-44 + Ed25519', 'RSA 3072', 'RSA 4096', 'ECDSA P-384', 'Ed25519']);
    expect(kindLabel('mldsa87-p384')).toBe('ML-DSA-87 + P-384');
    expect(kindLabel('rsa-2048')).toBe('RSA 2048');
    expect(kindLabel('ecdsa-p256')).toBe('ECDSA P-256');
    expect(kindLabel('ecdsa-p521')).toBe('ECDSA P-521');
    expect(kindLabel('ml-dsa')).toBe('ml-dsa');
  });
});

describe('shortKey and isMldsa', () => {
  it('keeps short lines and collapses long ones to their first and last characters', () => {
    expect(shortKey('ssh-rsa AAAA')).toBe('ssh-rsa AAAA');
    const long = 'ssh-mldsa44-ed25519 ' + 'A'.repeat(3000) + 'END';
    const short = shortKey(long);
    expect(long.length).toBeGreaterThan(COLLAPSE_OVER);
    expect(short.length).toBeLessThan(100);
    expect(short.startsWith('ssh-mldsa44-ed25519 AAAA')).toBe(true);
    expect(short.endsWith('AAAEND')).toBe(true);
  });

  it('tells ML-DSA kinds apart', () => {
    expect(['mldsa44-ed25519', 'mldsa87-p384'].every(isMldsa)).toBe(true);
    expect(['rsa-3072', 'ed25519'].some(isMldsa)).toBe(false);
  });
});

describe('DeviceKeyModel', () => {
  it('loads the key', async () => {
    const m = model();
    await m.load();
    expect(m.key?.kind).toBe('ed25519');
    expect(m.error).toBeNull();
    expect(m.hosts.map((h) => h.id)).toEqual(['h1', 'h2']);
  });

  it('keeps the key when the saved hosts cannot be read', async () => {
    const m = model({ deviceKey: () => Promise.resolve({ kind: 'rsa-3072' } as never), savedHosts: () => Promise.reject(new Error('x')) });
    await m.load();
    expect(m.key?.kind).toBe('rsa-3072');
    expect(m.hosts).toEqual([]);
  });

  it('shows the load error', async () => {
    const m = model({ deviceKey: () => Promise.reject(new Error('keystore locked')) });
    await m.load();
    expect(m.error).toBe('keystore locked');
    expect(m.key).toBeNull();
  });

  it('replaces a key that cannot be read only after a second tap', async () => {
    const mock = new MockDaemon();
    const asked: unknown[] = [];
    const m = model({
      deviceKey: () => Promise.reject(new Error('cannot read')),
      savedHosts: () => mock.savedHosts(),
      newDeviceKey: (...a) => (asked.push(a), mock.newDeviceKey(a[0])),
    });
    await m.load();
    await m.generate();
    expect(asked).toEqual([]);
    await m.load();
    expect(m.armed).toBe(false);
    await m.generate();
    await m.generate();
    expect(asked).toEqual([[DEFAULT_KIND, true]]);
    expect(m.key?.kind).toBe(DEFAULT_KIND);
    expect(m.error).toBeNull();
    m.start();
    await m.generate();
    await m.generate();
    expect(asked[1]).toEqual([DEFAULT_KIND, false]);
  });

  it('stays empty with no client', async () => {
    const m = model(null);
    await m.load();
    await m.generate();
    await m.generate();
    await m.forgetPrevious();
    await m.forgetPrevious();
    await m.send('h1');
    await m.removeOld('h1');
    await m.sendAll();
    expect(m.key).toBeNull();
  });

  it('defaults to ML-DSA-44 + Ed25519 and needs a second tap to generate', async () => {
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
    expect(m.key).toMatchObject({ kind: 'mldsa44-ed25519', weak: false });
    expect(m.key?.keys.map((k) => k.kind)).toEqual(['mldsa44-ed25519', 'rsa-3072']);
    expect(m.key?.previous.map((k) => k.kind)).toEqual(['ed25519']);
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

  it('asks for a second tap, then forgets the previous keys', async () => {
    const m = model();
    await m.load();
    m.start();
    await m.generate();
    await m.generate();
    expect(m.key?.previous).toHaveLength(1);
    await m.forgetPrevious();
    expect(m.forgetArmed).toBe(true);
    expect(m.key?.previous).toHaveLength(1);
    await m.forgetPrevious();
    expect(m.forgetArmed).toBe(false);
    expect(m.key?.previous).toEqual([]);
    expect(m.key?.kind).toBe('mldsa44-ed25519');
  });

  it('disarms the forget confirmation on request or when a host action starts', async () => {
    const m = model();
    await m.load();
    m.start();
    await m.generate();
    await m.generate();
    await m.forgetPrevious();
    m.disarmForget();
    expect(m.forgetArmed).toBe(false);
    await m.forgetPrevious();
    await m.send('h1');
    expect(m.forgetArmed).toBe(false);
  });

  it('shows a forget error and keeps the previous keys', async () => {
    const m = model();
    await m.load();
    m.start();
    await m.generate();
    await m.generate();
    const c = new DeviceKeyModel(() => ({ forgetPreviousDeviceKey: () => Promise.reject('disk full') }) as never);
    c.key = m.key;
    await c.forgetPrevious();
    await c.forgetPrevious();
    expect(c.error).toBe('disk full');
    expect(c.key?.previous).toHaveLength(1);
  });
});

describe('DeviceKeyModel paired servers', () => {
  const rotated = async (kind = 'mldsa44-ed25519') => {
    const m = model();
    await m.load();
    m.pick(kind);
    m.start();
    await m.generate();
    await m.generate();
    return m;
  };

  it('reloads the saved hosts after a rotation and starts every host as not sent', async () => {
    const m = await rotated();
    await vi.waitFor(() => expect(m.hosts).toHaveLength(2));
    expect(m.hostStatus('h1')).toBe('idle');
    expect(m.hostState('h1')).toEqual({ id: 'h1', sent: false, accepted: [], oldRemoved: false });
  });

  it('sends the key to a host and reports ML-DSA there, the fallback on an older server', async () => {
    const m = await rotated();
    await m.send('h1');
    await m.send('h2');
    expect(m.hostStatus('h1')).toBe('sent');
    expect(m.fallbackOnly('h1')).toBe(false);
    expect(m.fallbackOnly('h2')).toBe(true);
    expect(m.hostState('h2').accepted).toEqual(['rsa-3072']);
  });

  it('lists the keys stock OpenSSH accepts before the ML-DSA key', async () => {
    const m = await rotated();
    expect(m.key!.keys[0].kind).toBe('mldsa44-ed25519');
    expect(m.shown.map((k) => k.kind)).toEqual(['rsa-3072', 'mldsa44-ed25519']);
    expect(model(null).shown).toEqual([]);
  });

  it('is never a fallback when the new key is not ML-DSA', async () => {
    const m = await rotated('ecdsa-p384');
    await m.send('h2');
    expect(m.fallbackOnly('h2')).toBe(false);
  });

  it('shows the working state while a call runs and ignores a second call on the same host', async () => {
    let done!: (k: unknown) => void;
    let calls = 0;
    const m = model({ sendDeviceKey: () => (calls++, new Promise((r) => (done = r))) as never });
    const first = m.send('h1');
    expect(m.hostStatus('h1')).toBe('sending');
    await m.send('h1');
    done({ kind: 'x', keys: [], previous: [], hosts: [{ id: 'h1', sent: true, accepted: [], oldRemoved: false }] });
    await first;
    expect(calls).toBe(1);
    expect(m.working).toEqual({});
    expect(m.hostStatus('h1')).toBe('sent');
  });

  it('shows the removing state, then removes the old key', async () => {
    const m = await rotated();
    await m.send('h1');
    const p = m.removeOld('h1');
    expect(m.hostStatus('h1')).toBe('removing');
    await p;
    expect(m.hostStatus('h1')).toBe('removed');
  });

  it('keeps the daemon error of a host inline and clears it on the next try', async () => {
    const m = await rotated();
    await m.removeOld('h1');
    expect(m.hostErrors.h1).toBe('the new key does not work on alice@alice-workstation.lan yet: send it first');
    expect(m.hostStatus('h1')).toBe('idle');
    await m.send('h1');
    expect(m.hostErrors.h1).toBeUndefined();
  });

  it('sends to every host not done yet, continuing after a failure', async () => {
    const c = new MockDaemon();
    await c.saveHost({ id: 'o', label: 'Offline', host: 'o.lan', port: 22, user: 'a', auth: 'key', rememberPassword: false });
    const m = model(c);
    await m.load();
    m.start();
    await m.generate();
    await m.generate();
    await m.send('h1');
    await m.sendAll();
    expect(m.hostState('h2').sent).toBe(true);
    expect(m.hostErrors.o).toContain('is not paired yet');
    expect(m.hostErrors.h1).toBeUndefined();
  });

  it('names the hosts whose old key is not removed yet', async () => {
    const m = await rotated();
    await m.send('h1');
    await m.send('h2');
    await m.removeOld('h1');
    expect(m.pending().map((h) => h.id)).toEqual(['h2']);
    await m.removeOld('h2');
    expect(m.pending()).toEqual([]);
  });

  it('survives a reload: the status comes from the key the daemon returns', async () => {
    const c = new MockDaemon();
    const a = model(c);
    await a.load();
    a.start();
    await a.generate();
    await a.generate();
    await a.send('h2');
    const b = model(c);
    await b.load();
    expect(b.hostStatus('h2')).toBe('sent');
    expect(b.fallbackOnly('h2')).toBe(true);
  });
});
