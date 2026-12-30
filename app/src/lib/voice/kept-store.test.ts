import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { KEY_VOICE_KEPT } from '../storage';
import type { Job } from './core';
import { ANSWER_MS, KEPT_FOR_MS, keptStore, MAX_KEPT_BYTES } from './kept-store';
import { mockIdb } from './mock-idb';

const mem = new Map<string, string>();
beforeEach(() => void vi.stubGlobal('localStorage', { getItem: (k: string) => mem.get(k) ?? null, setItem: (k: string, v: string) => mem.set(k, v), removeItem: (k: string) => mem.delete(k) }));

const sound = (n = 160) => ({ pcm: Float32Array.from({ length: n }, (_, i) => Math.sin(i / 5) / 2), rate: 16000 });
const over = { spoken: 'All done.', from: 1, until: Infinity, heard: { from: 2, after: 100 } };

afterEach(() => {
  mem.clear();
  vi.restoreAllMocks();
});

describe('keptStore', () => {
  it('gives back after a reload what was kept, in the order it was said', async () => {
    const m = mockIdb();
    let t = 1000;
    const a = keptStore(m.idb, m.locks, () => t);
    a.save({ to: 'l1', sound: sound(), draft: true, over });
    t++;
    a.save({ to: null, text: 'fix it', gone: 'l2' });
    await a.load();
    expect(mem.has(KEY_VOICE_KEPT)).toBe(true);
    const back = await keptStore(m.idb, m.locks, () => t).load();
    expect(back).toMatchObject([
      { to: 'l1', draft: true, over, sound: { rate: 16000 } },
      { to: null, text: 'fix it', gone: 'l2' },
    ]);
    const { pcm } = back[0].sound!;
    expect(pcm).toHaveLength(160);
    sound().pcm.forEach((v, i) => expect(pcm[i]).toBeCloseTo(v, 3));
  });

  it('deletes a recording once it is sent, and leaves it when sending failed', async () => {
    const m = mockIdb();
    const s = keptStore(m.idb, m.locks);
    const job: Job = { to: 'l1', sound: sound() };
    s.save(job);
    (await s.claim(job))!(false);
    await s.load();
    expect(m.data.size).toBe(1);
    (await s.claim(job))!(true);
    await s.load();
    expect(m.data.size).toBe(0);
    expect(mem.has(KEY_VOICE_KEPT)).toBe(false);
    expect(m.held.size).toBe(0);
  });

  it('deletes what the user discards', async () => {
    const m = mockIdb();
    const s = keptStore(m.idb, m.locks);
    const jobs: Job[] = [{ to: 'l1', sound: sound() }, { to: 'l1', text: 'x' }];
    jobs.forEach((j) => s.save(j));
    s.drop(jobs);
    expect(await s.load()).toEqual([]);
    expect(m.data.size).toBe(0);
  });

  it.each([true, false])('lets one window only send a recording two of them show (locks: %s)', async (withLocks) => {
    const m = mockIdb();
    const locks = withLocks ? m.locks : undefined;
    const a = keptStore(m.idb, locks);
    const b = keptStore(m.idb, locks);
    const job: Job = { to: 'l1', sound: sound() };
    a.save(job);
    const [copy] = await a.load().then(() => b.load());
    const free = (await a.claim(job))!;
    if (withLocks) expect(await b.claim(copy)).toBeNull();
    free(true);
    await a.load();
    expect(await b.claim(copy)).toBeNull();
  });

  it('forgets a recording after a day', async () => {
    const m = mockIdb();
    let t = 1000;
    keptStore(m.idb, m.locks, () => t).save({ to: 'l1', sound: sound() });
    await vi.waitFor(() => expect(m.data.size).toBe(1));
    t += KEPT_FOR_MS;
    expect(await keptStore(m.idb, m.locks, () => t).load()).toHaveLength(1);
    t++;
    expect(await keptStore(m.idb, m.locks, () => t).load()).toEqual([]);
    expect(m.data.size).toBe(0);
    expect(mem.has(KEY_VOICE_KEPT)).toBe(false);
  });

  it('drops the oldest recordings over the size limit', async () => {
    const m = mockIdb();
    let t = 1000;
    m.data.set(`${t}:${MAX_KEPT_BYTES - 1000}:old`, { to: 'l1', text: 'old' });
    const s = keptStore(m.idb, m.locks, () => ++t);
    s.save({ to: 'l1', sound: sound(100) });
    expect(await s.load()).toHaveLength(2);
    s.save({ to: 'l1', sound: sound(1000) });
    expect((await s.load()).map((j) => j.sound?.pcm.length)).toEqual([100, 1000]);
  });

  it('sends from memory what a full disk refused only once the write ended', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const m = mockIdb({ full: () => true });
    const s = keptStore(m.idb, m.locks);
    const job: Job = { to: 'l1', sound: sound() };
    s.save(job);
    expect(await s.claim(job)).not.toBeNull();
    expect(m.data.size).toBe(0);
  });

  it('opens the database again when the connection was dropped', async () => {
    let drop = 0;
    const m = mockIdb({ broken: () => drop-- > 0 });
    const s = keptStore(m.idb, m.locks);
    const job: Job = { to: 'l1', sound: sound() };
    s.save(job);
    const free = (await s.claim(job))!;
    drop = 1;
    free(true);
    await s.load();
    expect(m.data.size).toBe(0);
  });

  it('never gives back what was sent while the database failed', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    let broken = false;
    const m = mockIdb({ broken: () => broken });
    const s = keptStore(m.idb, m.locks);
    const [sent, other]: Job[] = [{ to: 'l1', sound: sound() }, { to: 'l1', text: 'x' }];
    s.save(sent);
    s.save(other);
    const free = (await s.claim(sent))!;
    broken = true;
    free(true);
    await vi.waitFor(() => expect(mem.get(KEY_VOICE_KEPT)).toContain(sent.id));
    broken = false;
    expect(await keptStore(m.idb, m.locks).load()).toMatchObject([{ text: 'x' }]);
    expect(m.data.size).toBe(1);
    expect(mem.get(KEY_VOICE_KEPT)).toBe('1');
  });

  it('gives up on a database that never answers', async () => {
    vi.useFakeTimers();
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    try {
      const s = keptStore({ open: () => ({}) } as unknown as IDBFactory, mockIdb().locks);
      const job: Job = { to: 'l1', sound: sound() };
      s.save(job);
      const free = s.claim(job);
      await vi.advanceTimersByTimeAsync(ANSWER_MS);
      expect(await free).not.toBeNull();
      s.save(job);
      expect(await s.claim(job)).not.toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it('takes back a write that ends too late', async () => {
    vi.useFakeTimers();
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    try {
      const m = mockIdb({ slow: () => true });
      const s = keptStore(m.idb, m.locks);
      const job: Job = { to: 'l1', sound: sound() };
      s.save(job);
      const free = s.claim(job);
      await vi.advanceTimersByTimeAsync(3 * ANSWER_MS);
      (await free)!(true);
      await vi.advanceTimersByTimeAsync(3 * ANSWER_MS);
      expect(m.data.size).toBe(0);
    } finally {
      vi.useRealTimers();
    }
  });

  it('still deletes what was sent when the browser refuses a lock', async () => {
    const m = mockIdb();
    const s = keptStore(m.idb, { request: () => Promise.reject(new Error('no')) } as unknown as LockManager);
    const job: Job = { to: 'l1', sound: sound() };
    s.save(job);
    (await s.claim(job))!(true);
    await s.load();
    expect(m.data.size).toBe(0);
  });

  it.each(['no IndexedDB', 'a full disk'])('still lets voice retry with %s', async (what) => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    const m = mockIdb({ broken: () => true });
    const s = keptStore(what === 'no IndexedDB' ? undefined : m.idb, m.locks);
    const job: Job = { to: 'l1', sound: sound() };
    s.save(job);
    const free = await s.claim(job);
    expect(free).not.toBeNull();
    free!(true);
    expect(await s.load()).toEqual([]);
    expect(warn).toHaveBeenCalled();
  });
});
