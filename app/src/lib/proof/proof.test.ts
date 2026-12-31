import { afterEach, describe, expect, it, vi } from 'vitest';
import { MockDaemon } from '../daemon/mock';
import { DaemonError } from '../daemon/client';
import type { Proof, ProofFile } from '../types';
import { dataUrl, seen } from './proof';
import { checkAttach, checkCapture, cleanText, loopbackTarget } from './validate';
import cases from '../../../../tests/fixtures/proof-validation.json';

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

  it('builds a data url from a jpeg thumbnail reply', () => {
    expect(dataUrl({ mime: 'image/jpeg', data: '/9j/' })).toBe('data:image/jpeg;base64,/9j/');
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
    expect(types).toContain('task.updated');
    await expect(api.deleteProof(task.id, first.id)).rejects.toBeInstanceOf(DaemonError);
  });

  it('has no proofs for a task that has none, and 404s for an unknown task', async () => {
    const { m, api } = await seeded();
    const bare = m.tasks.find((t) => !m.proofs.has(t.id))!;
    expect((await api.taskProofs(bare.id)).proofs).toEqual([]);
    await expect(api.taskProofs('missing')).rejects.toBeInstanceOf(DaemonError);
  });
});

describe('proof writes of the mock daemon', () => {
  const setup = () => {
    const m = new MockDaemon({ live: false, delayMs: 0 });
    const task = m.tasks.find((t) => m.proofs.has(t.id))!;
    const base = `/v1/tasks/${task.id}/proofs`;
    const approvePr = () => {
      m.tasks.find((t) => t.id === task.id)!.termId = 'term-proof';
      return m.request('POST', `/v1/tasks/${task.id}/review`, { action: 'approve', approvePr: true, merge: false });
    };
    return { m, task, base, approvePr };
  };

  it.each(cases.attach)('refuses attach $body exactly as the daemon does', async (c) => {
    const { m, base } = setup();
    await expect(m.request('POST', base, c.body)).rejects.toMatchObject({ status: c.status, message: c.error });
  });

  it.each(cases.capture)('refuses capture $body exactly as the daemon does', async (c) => {
    const { m, base } = setup();
    await expect(m.request('POST', `${base}/capture`, c.body)).rejects.toMatchObject({ status: c.status, message: c.error });
  });

  it('answers an unknown task like the daemon', async () => {
    const m = new MockDaemon({ live: false, delayMs: 0 });
    await expect(m.request('POST', '/v1/tasks/nope/proofs/capture', { url: 'http://localhost:5173' })).rejects.toMatchObject({ status: 404, message: 'no task nope' });
  });

  it('refuses a listening-less port, empty and oversized files', async () => {
    const { m, base } = setup();
    await expect(m.request('POST', `${base}/capture`, { url: 'http://localhost:9' })).rejects.toMatchObject({ status: 424, message: 'nothing is listening on localhost:9: start the dev server first' });
    await expect(m.request('POST', base, { path: '/tmp/e2e/empty.png' })).rejects.toMatchObject({ status: 400, message: 'the file is empty' });
    await expect(m.request('POST', base, { path: '/tmp/e2e/huge.png' })).rejects.toMatchObject({ status: 413, message: 'a proof file may not exceed 8 MB' });
  });

  it('refuses a file outside the worktree and the temporary directory', async () => {
    const { m, task, base } = setup();
    const own = `${task.worktreePath ?? task.project}/shot.png`;
    m.proofFiles['/home/dev/shot.png'] = 10;
    m.proofFiles[own] = 10;
    await expect(m.request('POST', base, { path: '/home/dev/shot.png' })).rejects.toMatchObject({ status: 403, message: expect.stringContaining('copy the file into') });
    expect(await m.request('POST', base, { path: own })).toMatchObject({ name: 'shot' });
  });

  it('stores a capture and an attached video, and evicts past twenty', async () => {
    const { m, task, base } = setup();
    const cap = await m.request<Proof>('POST', `${base}/capture`, { url: ' http://localhost:5173/a ', theme: 'dark', name: 'x'.repeat(100) });
    expect(cap).toMatchObject({ kind: 'image', source: 'capture', url: 'http://localhost:5173/a' });
    expect(cap.name.length).toBe(80);
    const clip = await m.request<Proof>('POST', base, { path: '/tmp/e2e/clip.webm', note: ' ok ' });
    expect(clip).toMatchObject({ kind: 'video', source: 'attach', name: 'clip', note: 'ok' });
    expect(await m.request('GET', `${base}/${clip.id}/thumb`)).toEqual({ id: clip.id, none: true });
    for (let i = 0; i < 25; i++) await m.request('POST', base, { path: '/tmp/e2e/run.png' });
    expect((m.proofs.get(task.id) ?? []).length).toBe(20);
  });

  it('flags a private repository once images are opted in and leaves them out of the pull request', async () => {
    const { m, base, approvePr } = setup();
    m.proofRepoPrivate = true;
    await approvePr();
    expect(await m.request<Record<string, unknown>>('GET', base)).not.toHaveProperty('privateRepo');
    await m.request('PUT', '/v1/proofs/pr-images', { value: true });
    const plain = await m.request<Record<string, unknown>>('GET', base);
    expect(plain.privateRepo).toBe(true);
    const pr = await m.request<{ markdown: string; imageError: string; privateRepo: boolean; proofs: Proof[] }>('GET', `${base}?pr=1`);
    expect(pr.privateRepo).toBe(true);
    expect(pr.imageError).toContain('private');
    expect(pr.markdown).not.toContain('![');
    expect(pr.proofs.every((p) => !p.rawUrl)).toBe(true);
    m.proofRepoPrivate = false;
    await approvePr();
    const open = await m.request<{ markdown: string; proofs: Proof[] }>('GET', `${base}?pr=1`);
    expect(open.markdown).toContain('![');
    expect(open).not.toHaveProperty('privateRepo');
  });

  it('serves a thumbnail and keeps the setting off until asked', async () => {
    const { m, base, approvePr } = setup();
    const [first] = (await m.request<{ proofs: Proof[] }>('GET', base)).proofs;
    expect((await m.request<ProofFile>('GET', `${base}/${first.id}/thumb`)).data.startsWith('iVBORw0KGgo')).toBe(true);
    await expect(m.request('GET', `${base}/..%2Fx/thumb`)).rejects.toMatchObject({ status: 404 });
    expect(await m.request('GET', '/v1/proofs/pr-images')).toEqual({ value: false });
    await expect(m.request('PUT', '/v1/proofs/pr-images', { value: 'yes' })).rejects.toMatchObject({ status: 400, message: 'value must be a boolean' });
    expect((await m.request<{ markdown: string }>('GET', `${base}?pr=1`)).markdown).not.toContain('![');
    expect(await m.request('PUT', '/v1/proofs/pr-images', { value: true })).toEqual({ value: true });
    expect((await m.request<{ markdown: string }>('GET', base)).markdown).not.toContain('![');
    const listed = await m.request<{ markdown: string; imageError: string }>('GET', `${base}?pr=1`);
    expect(listed.markdown).not.toContain('![');
    expect(listed.imageError).toContain('not published');
    m.proofPublishError = 'quota reached';
    expect(await approvePr()).toMatchObject({ imageError: 'quota reached', task: { status: 'completed' } });
    expect((await m.request<{ imageError: string }>('GET', `${base}?pr=1`)).imageError).toContain('quota reached');
    m.proofPublishError = null;
    expect(await approvePr()).not.toHaveProperty('imageError');
    const on = await m.request<{ markdown: string; proofs: Proof[] }>('GET', `${base}?pr=1`);
    expect(on.markdown).toMatch(/!\[Settings page\]\(https:\/\/raw\.githubusercontent\.com\/example\/app\/overseer-proofs\//);
  });
});

describe('proof validation helpers', () => {
  it('reads hosts, ports and schemes like the daemon', () => {
    expect(loopbackTarget('http://localhost:5173/a?b=1')).toEqual({ host: 'localhost', port: 5173 });
    expect(loopbackTarget('https://127.0.0.1/')).toEqual({ host: '127.0.0.1', port: 443 });
    expect(loopbackTarget('http://[::1]:3000')).toEqual({ host: '::1', port: 3000 });
    expect(loopbackTarget('http://app.localhost:80').port).toBe(80);
    expect(() => loopbackTarget('http://[::1')).toThrow('invalid url');
    expect(() => loopbackTarget('http://evil.com\\.localhost:8080/')).toThrow();
  });

  it('trims and bounds text, and names attachments by their stem', () => {
    expect(cleanText('  a  ', 5)).toBe('a');
    expect(cleanText('   ', 5)).toBeUndefined();
    expect(cleanText(4, 5)).toBeUndefined();
    expect(checkAttach({ path: '/a/b.c.PNG' }, { '/a/b.c.PNG': 5 }, '/a')).toMatchObject({ name: 'b.c', ext: 'png' });
    expect(checkCapture({ url: 'http://localhost', theme: 3 }).dark).toBe(false);
  });
});
