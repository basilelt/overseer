import { afterEach, describe, expect, it, vi } from 'vitest';
import { MockDaemon } from '../daemon/mock';
import { DaemonError } from '../daemon/client';
import type { Proof, ProofFile } from '../types';
import { app } from '../state.svelte';
import { dataUrl, seen } from './proof';

afterEach(() => vi.unstubAllGlobals());

const proofApi = (m: MockDaemon) => ({
  taskProofs: (id: string) => m.request<{ proofs: Proof[]; markdown: string }>('GET', `/v1/tasks/${id}/proofs`),
  proofFile: (id: string, p: string) => m.request<ProofFile>('GET', `/v1/tasks/${id}/proofs/${p}`),
  deleteProof: (id: string, p: string) => m.request('DELETE', `/v1/tasks/${id}/proofs/${p}`),
});

describe('dataUrl', () => {
  it('builds a data url from the daemon reply', () => {
    expect(dataUrl({ mime: 'image/png', data: 'AAAA' })).toBe('data:image/png;base64,AAAA');
  });
});

describe('seen', () => {
  it('loads at once when there is no IntersectionObserver', () => {
    vi.stubGlobal('IntersectionObserver', undefined);
    const fn = vi.fn();
    seen({} as HTMLElement, fn);
    expect(fn).toHaveBeenCalledOnce();
  });

  it('loads once, when the node first scrolls into view', () => {
    let cb: (e: { isIntersecting: boolean }[]) => void = () => {};
    const io = { observe: vi.fn(), disconnect: vi.fn() };
    vi.stubGlobal('IntersectionObserver', function (f: typeof cb) {
      cb = f;
      return io;
    });
    const fn = vi.fn();
    const a = seen({} as HTMLElement, fn) as { destroy: () => void };
    expect(fn).not.toHaveBeenCalled();
    cb([{ isIntersecting: false }]);
    expect(fn).not.toHaveBeenCalled();
    cb([{ isIntersecting: true }]);
    expect(fn).toHaveBeenCalledOnce();
    expect(io.disconnect).toHaveBeenCalled();
    a.destroy();
  });
});

describe('proof routes of the mock daemon', () => {
  const seeded = async () => {
    const m = new MockDaemon({ live: false, delayMs: 0 });
    const task = m.tasks.find((t) => m.proofs.has(t.id))!;
    return { m, task, api: proofApi(m) };
  };

  it('lists the proofs of a task with a markdown section', async () => {
    const { task, api } = await seeded();
    const got = await api.taskProofs(task.id);
    expect(got.proofs.length).toBe(3);
    expect(got.markdown.startsWith('## Visual proof\n')).toBe(true);
    expect(got.markdown).toContain('- **Settings page** at `a1b2c3d`, captured from http://localhost:5173/settings');
  });

  it('serves a proof as base64 and refuses an unknown one', async () => {
    const { task, api } = await seeded();
    const [first] = (await api.taskProofs(task.id)).proofs;
    const f = await api.proofFile(task.id, first.id);
    expect(f.mime).toBe('image/png');
    expect(f.data.startsWith('iVBORw0KGgo')).toBe(true);
    await expect(api.proofFile(task.id, 'nope')).rejects.toMatchObject({ status: 404 });
  });

  it('deletes a proof and tells the app', async () => {
    const { m, task, api } = await seeded();
    const types: string[] = [];
    m.subscribe((e) => types.push(e.type));
    const [first] = (await api.taskProofs(task.id)).proofs;
    await api.deleteProof(task.id, first.id);
    expect((await api.taskProofs(task.id)).proofs.length).toBe(2);
    expect(types).toContain('proof.removed');
    await expect(api.deleteProof(task.id, first.id)).rejects.toBeInstanceOf(DaemonError);
  });

  it('has no proofs for a task that has none, and 404s for an unknown task', async () => {
    const { m, api } = await seeded();
    const bare = m.tasks.find((t) => !m.proofs.has(t.id))!;
    expect((await api.taskProofs(bare.id)).proofs).toEqual([]);
    await expect(api.taskProofs('missing')).rejects.toBeInstanceOf(DaemonError);
  });
});

describe('proof events', () => {
  it('reach the listeners of the task they name', () => {
    const fn = vi.fn();
    const off = app.onProof(fn);
    const event = (type: string, data: object) => ({ type, data }) as never;
    app.onEvent(event('proof.added', { taskId: 't1' }));
    app.onEvent(event('proof.removed', { taskId: 't2', id: 'p' }));
    app.onEvent(event('proof.added', {}));
    expect(fn.mock.calls).toEqual([['t1'], ['t2']]);
    off();
    app.onEvent(event('proof.added', { taskId: 't3' }));
    expect(fn).toHaveBeenCalledTimes(2);
  });
});
