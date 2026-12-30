import { describe, expect, it } from 'vitest';
import { HostKeys } from './hostkeys';
import { memoryKV } from './store';

const A = { algorithm: 'ssh-ed25519', fingerprint: 'SHA256:aaa' };

describe('HostKeys', () => {
  it('knows nothing about a host it has not seen', async () => {
    expect(await new HostKeys(memoryKV()).get('relay/box:22')).toBeUndefined();
  });

  it('pins a key and gives it back', async () => {
    const h = new HostKeys(memoryKV());
    await h.put('box:22', A);
    expect(await h.get('box:22')).toEqual(A);
  });

  it('keeps one pin per host and relay', async () => {
    const h = new HostKeys(memoryKV());
    await h.put('r1/box:22', A);
    await h.put('r2/box:22', { ...A, fingerprint: 'SHA256:bbb' });
    expect((await h.get('r1/box:22'))!.fingerprint).toBe('SHA256:aaa');
    expect((await h.get('r2/box:22'))!.fingerprint).toBe('SHA256:bbb');
    expect(await h.get('box:22')).toBeUndefined();
  });

  it('replaces a pin when put again', async () => {
    const h = new HostKeys(memoryKV());
    await h.put('box:22', A);
    await h.put('box:22', { ...A, fingerprint: 'SHA256:new' });
    expect((await h.get('box:22'))!.fingerprint).toBe('SHA256:new');
  });

  it('forgets one pin and leaves the others', async () => {
    const h = new HostKeys(memoryKV());
    await h.put('a:22', A);
    await h.put('b:22', A);
    await h.forget('a:22');
    expect(await h.get('a:22')).toBeUndefined();
    expect(await h.get('b:22')).toEqual(A);
  });

  it('forgets what the host presented through every relay', async () => {
    const h = new HostKeys(memoryKV());
    for (const id of ['r1/box:22', 'r2/box:22', 'box:22', 'r1/box:2222']) await h.put(id, A);
    await h.forget('r2/box:22');
    expect(await h.elsewhere('r3/box:22')).toEqual([]);
    expect(await h.get('r1/box:2222')).toEqual(A);
  });

  it('forgets a host that was never pinned without failing', async () => {
    await expect(new HostKeys(memoryKV()).forget('nope')).resolves.toBeUndefined();
  });

  it('does not share pins with other sections of the store', async () => {
    const kv = memoryKV();
    await kv.put('meta', 'box:22', { fingerprint: 'x' });
    expect(await new HostKeys(kv).get('box:22')).toBeUndefined();
  });

  it('surfaces a failing store instead of trusting silently', async () => {
    const broken = {
      get: async () => {
        throw new Error('IndexedDB unavailable');
      },
      put: async () => {
        throw new Error('quota exceeded');
      },
      del: async () => undefined,
      keys: async () => [],
    };
    const h = new HostKeys(broken);
    await expect(h.get('box:22')).rejects.toThrow('IndexedDB unavailable');
    await expect(h.put('box:22', A)).rejects.toThrow('quota exceeded');
  });
});

