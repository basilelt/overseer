import { KEY_VOICE_KEPT, readItem, removeItem, writeItem } from '../storage';
import { errorText } from '../error-text';
import type { Job } from './core';

export const KEPT_FOR_MS = 24 * 60 * 60 * 1000;
export const MAX_KEPT_BYTES = 32 * 1024 * 1024;

export interface KeptStore {
  save(job: Job): void;
  /** Reserves a job before it is sent: null when another window has sent or discarded it. `done` deletes it. */
  claim(job: Job): Promise<((done: boolean) => void) | null>;
  drop(jobs: Job[]): void;
  load(): Promise<Job[]>;
}

type Saved = Omit<Job, 'sound'> & { rate?: number; pcm?: Int16Array };

const pack = ({ sound, ...job }: Job): Saved => (sound ? { ...job, rate: sound.rate, pcm: Int16Array.from(sound.pcm, (v) => Math.max(-1, Math.min(1, v)) * 0x7fff) } : job);
const unpack = ({ pcm, rate, ...job }: Saved): Job => (pcm && rate ? { ...job, sound: { pcm: Float32Array.from(pcm, (v) => v / 0x7fff), rate } } : job);

const STORE = 'kept';
/** A database that takes longer never answers. */
export const ANSWER_MS = 5000;
const SILENT = new Error('IndexedDB does not answer');
const savedAt = (id: string) => Number(id.split(':')[0]);
const bytes = (id: string) => Number(id.split(':')[1]);

const asked = <T>(req: IDBRequest<T>, tx?: IDBTransaction) =>
  new Promise<T>((resolve, reject) => {
    const failed = () => reject(tx?.error ?? req.error ?? new Error('IndexedDB failed'));
    const done = () => (clearTimeout(timer), resolve(req.result));
    const timer = setTimeout(() => {
      try {
        // Left to end late, it would bring back what was sent from memory.
        tx?.abort();
      } catch {
        return done();
      }
      reject(SILENT);
    }, ANSWER_MS);
    // A full disk is only told when the transaction ends.
    if (tx) (tx.oncomplete = done), (tx.onabort = failed);
    else req.onsuccess = done;
    req.onerror = failed;
  });

export function keptStore(idb: IDBFactory | undefined = globalThis.indexedDB, locks: LockManager | undefined = globalThis.navigator?.locks, now: () => number = Date.now): KeptStore {
  const here = new Set<string>();
  let silent = false;
  /** The flag also names what was sent or discarded but is still in a database that failed, so that it never comes back. */
  const flag = () => readItem(KEY_VOICE_KEPT) ?? '1';
  let db: Promise<IDBDatabase> | undefined;
  let last: Promise<unknown> = Promise.resolve();

  const open = () => {
    if (silent) return Promise.reject(SILENT);
    if (!idb) return Promise.reject(new Error('no IndexedDB'));
    db ??= (() => {
      const req = idb.open('overseer-voice', 1);
      req.onupgradeneeded = () => req.result.createObjectStore(STORE);
      return asked(req).then((d) => ((d.onclose = () => (db = undefined)), d));
    })();
    db.catch(() => (db = undefined));
    return db;
  };
  const once = async <T>(mode: IDBTransactionMode, f: (s: IDBObjectStore) => IDBRequest<T>) => {
    const tx = (await open()).transaction(STORE, mode);
    return asked(f(tx.objectStore(STORE)), tx);
  };
  /** Phones drop the connection in the background: tried again on a new one. */
  const on = <T>(mode: IDBTransactionMode, f: (s: IDBObjectStore) => IDBRequest<T>) =>
    once(mode, f).catch((e) => {
      silent ||= e === SILENT;
      if (silent) throw e;
      db = undefined;
      return once(mode, f);
    });
  const ids = async () => (await on('readonly', (s) => s.getAllKeys())).map(String).sort((a, b) => savedAt(a) - savedAt(b));
  const remove = async (id: string) => {
    here.delete(id);
    try {
      await on('readwrite', (s) => s.delete(id));
    } catch (e) {
      writeItem(KEY_VOICE_KEPT, `${flag()},${id}`);
      throw e;
    }
  };
  const inTurn = <T>(f: () => Promise<T>, fallback: T): Promise<T> => {
    const p = last.then(f).catch((e) => {
      console.warn('voice: kept recordings', errorText(e));
      return fallback;
    });
    last = p;
    return p;
  };

  async function trim(room: number) {
    let total = room;
    for (const id of (await ids()).reverse()) {
      total += bytes(id);
      if (total > MAX_KEPT_BYTES || now() - savedAt(id) > KEPT_FOR_MS) await remove(id);
    }
  }

  function drop(jobs: Job[]) {
    const gone = jobs.flatMap((j) => (j.id ? [j.id] : []));
    if (!gone.length) return Promise.resolve();
    return inTurn(async () => {
      let failed: unknown;
      for (const id of gone) if (here.has(id)) await remove(id).catch((e) => (failed = e));
      if (failed) throw failed;
      if (!(await ids()).length) removeItem(KEY_VOICE_KEPT);
    }, undefined);
  }

  return {
    drop: (jobs) => void drop(jobs),
    save(job) {
      const saved = pack(job);
      const size = (saved.pcm?.byteLength ?? 0) + (job.text?.length ?? 0) * 2;
      const id = `${now()}:${size}:${Math.random().toString(36).slice(2)}`;
      job.id = id;
      void inTurn(async () => {
        await trim(size);
        await on('readwrite', (s) => s.put({ ...saved, id }, id));
        here.add(id);
        writeItem(KEY_VOICE_KEPT, flag());
      }, undefined);
    },
    async claim(job) {
      await last;
      const id = job.id;
      if (!id || !here.has(id)) return () => {};
      const left = () => inTurn(async () => (await on('readonly', (s) => s.count(id))) > 0, true);
      if (!locks) return (await left()) ? (done) => void (done && drop([job])) : null;
      return new Promise((resolve) => {
        locks
          .request(`overseer-voice-${id}`, { ifAvailable: true }, async (lock) => {
            if (!lock || !(await left())) return resolve(null);
            await new Promise<void>((free) => resolve((done) => void (done ? drop([job]) : Promise.resolve()).then(free)));
          })
          .catch(() => resolve((done) => void (done && drop([job]))));
      });
    },
    load: () =>
      inTurn(async () => {
        const done = flag().split(',').slice(1);
        for (const id of done) await on('readwrite', (s) => s.delete(id));
        if (done.length) writeItem(KEY_VOICE_KEPT, '1');
        await trim(0);
        const jobs: Job[] = [];
        for (const id of await ids()) {
          const saved = await on<Saved | undefined>('readonly', (s) => s.get(id));
          if (!saved) continue;
          here.add(id);
          jobs.push(unpack(saved));
        }
        if (!jobs.length) removeItem(KEY_VOICE_KEPT);
        return jobs;
      }, []),
  };
}
