import { KEY_VOICE_KEPT, removeItem, writeItem } from '../storage';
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
const savedAt = (id: string) => Number(id.split(':')[0]);
const bytes = (id: string) => Number(id.split(':')[1]);

const asked = <T>(req: IDBRequest<T>) =>
  new Promise<T>((resolve, reject) => {
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error ?? new Error('IndexedDB failed'));
  });

export function keptStore(idb: IDBFactory | undefined = globalThis.indexedDB, locks: LockManager | undefined = globalThis.navigator?.locks, now: () => number = Date.now): KeptStore {
  const here = new Set<string>();
  let db: Promise<IDBDatabase> | undefined;
  let last: Promise<unknown> = Promise.resolve();

  const open = () => {
    if (!idb) return Promise.reject(new Error('no IndexedDB'));
    db ??= (() => {
      const req = idb.open('overseer-voice', 1);
      req.onupgradeneeded = () => req.result.createObjectStore(STORE);
      return asked(req);
    })();
    db.catch(() => (db = undefined));
    return db;
  };
  const on = async <T>(mode: IDBTransactionMode, f: (s: IDBObjectStore) => IDBRequest<T>) => asked(f((await open()).transaction(STORE, mode).objectStore(STORE)));
  const ids = async () => (await on('readonly', (s) => s.getAllKeys())).map(String).sort((a, b) => savedAt(a) - savedAt(b));
  const remove = async (id: string) => {
    await on('readwrite', (s) => s.delete(id));
    here.delete(id);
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
      for (const id of gone) if (here.has(id)) await remove(id);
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
        writeItem(KEY_VOICE_KEPT, '1');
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
          .catch(() => resolve(() => {}));
      });
    },
    load: () =>
      inTurn(async () => {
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
