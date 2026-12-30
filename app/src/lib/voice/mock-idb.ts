type Req = { result?: unknown; error?: Error; onsuccess?: () => void; onerror?: () => void; onupgradeneeded?: () => void };

/** The part of IndexedDB and Web Locks voice uses: share `data` and `locks` between two stores to play two windows, or a reload. */
export function mockIdb(o: { broken?: () => boolean } = {}) {
  const data = new Map<string, unknown>();
  const answer = (f: () => unknown): Req => {
    const req: Req = {};
    queueMicrotask(() => {
      if (o.broken?.()) {
        req.error = new Error('quota');
        return req.onerror?.();
      }
      req.result = f();
      req.onupgradeneeded?.();
      req.onsuccess?.();
    });
    return req;
  };
  const store = {
    put: (v: unknown, k: string) => ((v = structuredClone(v)), answer(() => data.set(k, v))),
    get: (k: string) => answer(() => data.get(k)),
    count: (k: string) => answer(() => Number(data.has(k))),
    delete: (k: string) => answer(() => data.delete(k)),
    getAllKeys: () => answer(() => [...data.keys()]),
  };
  const idb = { open: () => answer(() => ({ createObjectStore: () => store, transaction: () => ({ objectStore: () => store }) })) } as unknown as IDBFactory;
  const held = new Set<string>();
  const locks = {
    async request(name: string, _o: unknown, f: (l: object | null) => Promise<void>) {
      if (held.has(name)) return f(null);
      held.add(name);
      try {
        await f({});
      } finally {
        held.delete(name);
      }
    },
  } as unknown as LockManager;
  return { data, idb, locks, held };
}
