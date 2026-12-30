import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import ProofStrip from './ProofStrip.svelte';

const request = vi.fn();
const notify = vi.fn();
const listeners = new Set<(a: unknown, b: unknown, e: unknown) => void>();

vi.mock('../../state.svelte', () => ({ app: { requireClient: () => ({ request }), onChange: (f: never) => (listeners.add(f), () => listeners.delete(f)), notify: (...a: unknown[]) => notify(...a) } }));

const proof = { id: 'p1', name: 'login.png', kind: 'image', createdAt: 1700000000000 };
let proofs = [proof];
let comp: Record<string, unknown> | null = null;

const q = (sel: string) => document.body.querySelector<HTMLElement>(sel);
const deleteBtn = () => q('.light header .btn.danger');

async function openProof() {
  comp = mount(ProofStrip, { target: document.body, props: { taskId: 't1' } });
  await vi.waitFor(() => expect(q('.thumb')).not.toBeNull());
  q('.thumb')!.click();
  flushSync();
}

beforeEach(() => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
  proofs = [proof];
  request.mockReset();
  notify.mockReset();
  request.mockImplementation(async (method: string, path: string) => {
    if (method === 'DELETE') {
      proofs = [];
      return {};
    }
    if (path.endsWith('/proofs')) return { proofs, markdown: '' };
    return { none: true };
  });
});

afterEach(() => {
  if (comp) unmount(comp);
  comp = null;
  document.body.innerHTML = '';
  vi.useRealTimers();
});

describe('ProofStrip delete', () => {
  it('asks for a second click before deleting and then removes the proof', async () => {
    await openProof();
    expect(deleteBtn()!.textContent).toContain('Delete');
    deleteBtn()!.click();
    flushSync();
    expect(request).not.toHaveBeenCalledWith('DELETE', expect.anything());
    expect(deleteBtn()!.textContent).not.toBe('Delete');
    deleteBtn()!.click();
    await vi.waitFor(() => expect(request).toHaveBeenCalledWith('DELETE', '/v1/tasks/t1/proofs/p1'));
    await vi.waitFor(() => expect(q('.proof')).toBeNull());
    expect(q('.light')).toBeNull();
  });

  it('disarms when the confirmation window passes without a second click', async () => {
    await openProof();
    const idle = deleteBtn()!.textContent;
    deleteBtn()!.click();
    flushSync();
    expect(deleteBtn()!.textContent).not.toBe(idle);
    vi.advanceTimersByTime(10_000);
    flushSync();
    expect(deleteBtn()!.textContent).toBe(idle);
    expect(request).not.toHaveBeenCalledWith('DELETE', expect.anything());
  });

  it('reports a failed delete and keeps the proof open', async () => {
    await openProof();
    request.mockImplementation(async (method: string) => {
      if (method === 'DELETE') throw new Error('boom');
      return { none: true };
    });
    deleteBtn()!.click();
    flushSync();
    deleteBtn()!.click();
    await vi.waitFor(() => expect(notify).toHaveBeenCalledWith('boom', 'error'));
    expect(q('.light')).not.toBeNull();
  });
});

describe('ProofStrip loading', () => {
  it('keeps an image that was loading while the task was updated', async () => {
    let release = (_: unknown) => {};
    request.mockImplementation((_: string, path: string) =>
      path.endsWith('/proofs') ? Promise.resolve({ proofs, markdown: '' }) : path.endsWith('/thumb') ? Promise.resolve({ none: true }) : new Promise((r) => (release = r)),
    );
    await openProof();
    await vi.waitFor(() => expect(request).toHaveBeenCalledWith('GET', '/v1/tasks/t1/proofs/p1'));
    const lists = () => request.mock.calls.filter((c) => c[1].endsWith('/proofs')).length;
    for (const f of listeners) f(null, null, { type: 'task.updated', data: { task: { id: 't1' } } });
    await vi.waitFor(() => expect(lists()).toBe(2));
    release({ id: 'p1', mime: 'image/png', kind: 'image', data: 'AAAA' });
    await vi.waitFor(() => expect(q('.light img')).not.toBeNull());
  });
});
