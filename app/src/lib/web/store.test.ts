import { describe, expect, it } from 'vitest';
import { idbKV, memoryKV } from './store';

type Handler = (() => void) | null;

function fakeIdb(opts: { failOpen?: boolean; failTx?: boolean } = {}): IDBFactory {
  const data = new Map<string, Map<string, unknown>>();
  const request = (run: () => unknown) => {
    const req: { result?: unknown; error?: Error; onsuccess: Handler; onerror: Handler } = { onsuccess: null, onerror: null };
    return { req, fire: () => ((req.result = run()), req) };
  };
  const db = {
    createObjectStore: (n: string) => data.set(n, new Map()),
    transaction(name: string) {
      const tx: { oncomplete: Handler; onerror: Handler; onabort: Handler; error?: Error; objectStore: (n: string) => unknown } = {
        oncomplete: null,
        onerror: null,
        onabort: null,
        objectStore: () => {
          const store = data.get(name)!;
          const op = (f: () => unknown) => {
            const r = request(f);
            queueMicrotask(() => {
              if (opts.failTx) {
                tx.error = new Error('tx failed');
                return tx.onerror?.();
              }
              r.fire();
              tx.oncomplete?.();
            });
            return r.req;
          };
          return {
            get: (k: string) => op(() => store.get(k)),
            put: (v: unknown, k: string) => op(() => store.set(k, v)),
            delete: (k: string) => op(() => store.delete(k)),
          };
        },
      };
      return tx;
    },
  };
  return {
    open: () => {
      const req: { result: unknown; error?: Error; onupgradeneeded: Handler; onsuccess: Handler; onerror: Handler } = { result: db, onupgradeneeded: null, onsuccess: null, onerror: null };
      queueMicrotask(() => {
        if (opts.failOpen) {
          req.error = new Error('denied');
          return req.onerror?.();
        }
        req.onupgradeneeded?.();
        req.onsuccess?.();
      });
      return req;
    },
  } as unknown as IDBFactory;
}

describe('memoryKV', () => {
  it('stores, reads and deletes per section', async () => {
    const kv = memoryKV();
    await kv.put('meta', 'a', 1);
    await kv.put('keys', 'a', 2);
    expect(await kv.get('meta', 'a')).toBe(1);
    expect(await kv.get('keys', 'a')).toBe(2);
    await kv.del('meta', 'a');
    expect(await kv.get('meta', 'a')).toBeUndefined();
  });
});

describe('idbKV', () => {
  it('round-trips values through IndexedDB sections', async () => {
    const kv = idbKV(fakeIdb());
    await kv.put('known', 'host:22', { fingerprint: 'SHA256:x' });
    expect(await kv.get('known', 'host:22')).toEqual({ fingerprint: 'SHA256:x' });
    expect(await kv.get('known', 'other')).toBeUndefined();
    await kv.del('known', 'host:22');
    expect(await kv.get('known', 'host:22')).toBeUndefined();
  });

  it('reports a database that cannot be opened and retries on the next call', async () => {
    const kv = idbKV(fakeIdb({ failOpen: true }));
    await expect(kv.get('meta', 'x')).rejects.toThrow('denied');
    await expect(kv.get('meta', 'x')).rejects.toThrow('denied');
  });

  it('reports a failed transaction', async () => {
    const kv = idbKV(fakeIdb({ failTx: true }));
    await expect(kv.put('meta', 'x', 1)).rejects.toThrow('tx failed');
  });
});
