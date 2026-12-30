export type Section = 'meta' | 'keys' | 'known';

export interface KV {
  get<T>(section: Section, key: string): Promise<T | undefined>;
  put(section: Section, key: string, value: unknown): Promise<void>;
  del(section: Section, key: string): Promise<void>;
  keys(section: Section): Promise<string[]>;
}

export function memoryKV(): KV {
  const m = new Map<string, unknown>();
  return {
    get: async <T>(s: Section, k: string) => m.get(`${s}/${k}`) as T | undefined,
    put: async (s, k, v) => void m.set(`${s}/${k}`, v),
    del: async (s, k) => void m.delete(`${s}/${k}`),
    keys: async (s) => [...m.keys()].filter((k) => k.startsWith(`${s}/`)).map((k) => k.slice(s.length + 1)),
  };
}

const SECTIONS: Section[] = ['meta', 'keys', 'known'];

export function idbKV(factory: IDBFactory = indexedDB, name = 'overseer-web'): KV {
  let db: Promise<IDBDatabase> | undefined;
  const open = () =>
    (db ??= new Promise<IDBDatabase>((resolve, reject) => {
      const req = factory.open(name, 1);
      req.onupgradeneeded = () => {
        for (const s of SECTIONS) req.result.createObjectStore(s);
      };
      req.onsuccess = () => resolve(req.result);
      req.onerror = () => {
        db = undefined;
        reject(req.error ?? new Error('IndexedDB is not available'));
      };
    }));
  const run = async <T>(section: Section, mode: IDBTransactionMode, f: (s: IDBObjectStore) => IDBRequest<T>): Promise<T> => {
    const d = await open();
    return new Promise<T>((resolve, reject) => {
      const tx = d.transaction(section, mode);
      const req = f(tx.objectStore(section));
      tx.oncomplete = () => resolve(req.result);
      tx.onerror = () => reject(tx.error ?? new Error('IndexedDB failed'));
      tx.onabort = () => reject(tx.error ?? new Error('IndexedDB aborted'));
    });
  };
  return {
    get: <T>(s: Section, k: string) => run<T | undefined>(s, 'readonly', (o) => o.get(k)),
    put: async (s, k, v) => void (await run(s, 'readwrite', (o) => o.put(v, k))),
    del: async (s, k) => void (await run(s, 'readwrite', (o) => o.delete(k))),
    keys: async (s) => (await run(s, 'readonly', (o) => o.getAllKeys())).map(String),
  };
}
