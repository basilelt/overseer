import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import ProofStrip from './ProofStrip.svelte';

const request = vi.fn();
const notify = vi.fn();

vi.mock('../../state.svelte', () => ({ app: { requireClient: () => ({ request }), onChange: () => () => {}, notify: (...a: unknown[]) => notify(...a) } }));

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
