import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import ProofStrip from './ProofStrip.svelte';
import ReviewDialog from './ReviewDialog.svelte';
import { STEPS } from '../../tour/steps';

const request = vi.fn();
const notify = vi.fn();
const listeners = new Set<(a: unknown, b: unknown, e: unknown) => void>();

vi.mock('../../state.svelte', () => ({
  projectName: () => 'demo',
  app: {
    data: { tasks: [{ id: 't1', number: 1, title: 'Login', agent: 'claude', lineId: 'l1' }] },
    overlayArg: 't1',
    requireClient: () => ({ request }),
    onChange: (f: never) => (listeners.add(f), () => listeners.delete(f)),
    notify: (...a: unknown[]) => notify(...a),
  },
}));
vi.mock('../review/ReviewView.svelte', () => ({ default: () => {} }));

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
  vi.unstubAllGlobals();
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

describe('ProofStrip files', () => {
  const file = (mime: string) => ({ id: 'p', mime, kind: 'image', data: 'AAAA' });
  const thumbs = () => [...document.body.querySelectorAll<HTMLElement>('.thumb')];
  const asked = () => request.mock.calls.map((c) => c[1] as string).filter((p) => !p.endsWith('/proofs'));

  type Seen = (e: { isIntersecting: boolean }[]) => void;
  const views = new Map<Element, Seen>();
  const scroll = (i: number, isIntersecting = true) => views.get(thumbs()[i])!([{ isIntersecting }]);

  beforeEach(() => {
    views.clear();
    vi.stubGlobal(
      'IntersectionObserver',
      class {
        constructor(private cb: Seen) {}
        observe(node: Element) {
          views.set(node, this.cb);
        }
        disconnect() {}
      },
    );
    proofs = ['p1', 'p2', 'p3'].map((id) => ({ ...proof, id, name: `${id}.png` }));
    request.mockImplementation(async (_: string, path: string) => (path.endsWith('/proofs') ? { proofs, markdown: '' } : file(path.endsWith('/thumb') ? 'image/webp' : 'image/png')));
  });

  async function strip() {
    comp = mount(ProofStrip, { target: document.body, props: { taskId: 't1' } });
    await vi.waitFor(() => expect(thumbs()).toHaveLength(3));
  }

  it('draws small thumbnails and loads the full file only when one is opened, once', async () => {
    await strip();
    [0, 1, 2].forEach((i) => scroll(i));
    await vi.waitFor(() => expect(document.body.querySelectorAll('.thumb img')).toHaveLength(3));
    expect(q('.thumb img')!.getAttribute('src')).toBe('data:image/webp;base64,AAAA');
    expect(asked()).toEqual(['p1', 'p2', 'p3'].map((id) => `/v1/tasks/t1/proofs/${id}/thumb`));
    for (let i = 0; i < 2; i++) {
      thumbs()[1].click();
      flushSync();
      await vi.waitFor(() => expect(q('.light img')?.getAttribute('src')).toBe('data:image/png;base64,AAAA'));
      q('.light .icon-btn')!.click();
      flushSync();
      expect(q('.light')).toBeNull();
    }
    expect(asked().slice(3)).toEqual(['/v1/tasks/t1/proofs/p2']);
  });

  it('loads the thumbnail of an image, not of a video, when it scrolls into view', async () => {
    proofs[0].kind = 'video';
    await strip();
    scroll(0);
    scroll(2, false);
    expect(asked()).toEqual([]);
    scroll(2);
    await vi.waitFor(() => expect(thumbs()[2].querySelector('img')).not.toBeNull());
    expect(asked()).toEqual(['/v1/tasks/t1/proofs/p3/thumb']);
  });

  it('closes the full size on Escape before the dialog under it can', async () => {
    const under = vi.fn();
    window.addEventListener('keydown', under);
    const escape = () => {
      document.body.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }));
      flushSync();
    };
    await strip();
    thumbs()[0].click();
    flushSync();
    escape();
    expect(q('.light')).toBeNull();
    expect(under).not.toHaveBeenCalled();
    escape();
    expect(under).toHaveBeenCalledOnce();
    window.removeEventListener('keydown', under);
  });

  it('warns only when a private repository would hide the images', async () => {
    await strip();
    expect(q('.warn')).toBeNull();
    request.mockImplementation(async (_: string, path: string) => (path.endsWith('/proofs') ? { proofs, markdown: '', privateRepo: true } : { none: true }));
    for (const f of listeners) f(null, null, { type: 'task.updated', data: { task: { id: 't1' } } });
    await vi.waitFor(() => expect(q('.warn[role="status"]')?.textContent).toMatch(/private/i));
    expect(document.body.querySelectorAll('.warn')).toHaveLength(1);
  });

  it('is what the tour points at, and sits above the diff in the review dialog', async () => {
    comp = mount(ReviewDialog, { target: document.body, props: { onclose: () => {} } });
    await vi.waitFor(() => expect(thumbs()).toHaveLength(3));
    const strip = q('.proof')!;
    expect(strip.compareDocumentPosition(q('.frame')!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(strip.matches(`[data-tour="${STEPS.find((s) => s.id === 'visualProof')!.targets[0]}"]`)).toBe(true);
  });
});
