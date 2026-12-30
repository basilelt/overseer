type Req = { result?: unknown; error?: Error; onsuccess?: () => void; onerror?: () => void; onupgradeneeded?: () => void };

/** The part of IndexedDB and Web Locks voice uses: share `data` and `locks` between two stores to play two windows, or a reload. */
export function mockIdb(o: { broken?: () => boolean; full?: () => boolean; slow?: () => boolean } = {}) {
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
  const transaction = () => {
    let aborted = false;
    const tx: { oncomplete?: () => void; onabort?: () => void; error?: Error; abort?: () => void } = { abort: () => void (aborted = true) };
    /** Only a transaction that completes has written. */
    const run = (f: () => unknown, write?: () => void) => {
      const req = answer(f);
      const later = (f: () => void) => (write && o.slow?.() ? setTimeout(f, 8000) : queueMicrotask(f));
      queueMicrotask(() =>
        later(() => {
          if (aborted) return;
          if (!req.error && !(write && o.full?.())) return (write?.(), tx.oncomplete?.());
          tx.error = req.error ?? new Error('quota');
          tx.onabort?.();
        }),
      );
      return req;
    };
    const store = {
      put: (v: unknown, k: string) => ((v = structuredClone(v)), run(() => k, () => data.set(k, v))),
      get: (k: string) => run(() => data.get(k)),
      count: (k: string) => run(() => Number(data.has(k))),
      delete: (k: string) => run(() => undefined, () => data.delete(k)),
      getAllKeys: () => run(() => [...data.keys()]),
    };
    return Object.assign(tx, { objectStore: () => store });
  };
  const idb = { open: () => answer(() => ({ createObjectStore: () => {}, transaction })) } as unknown as IDBFactory;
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
