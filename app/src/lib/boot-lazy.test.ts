import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const mem = new Map<string, string>();
beforeEach(() => void vi.stubGlobal('localStorage', { getItem: (k: string) => mem.get(k) ?? null, setItem: (k: string, v: string) => mem.set(k, v), removeItem: (k: string) => mem.delete(k) }));

const restore = vi.fn();
const start = vi.fn();
const restoreKept = vi.fn();
vi.mock('./git/live-actions', () => ({ restoreLiveReview: restore }));
vi.mock('./voice/voice.svelte', () => ({ voice: { start, restoreKept } }));

afterEach(() => {
  vi.clearAllMocks();
  mem.clear();
});

describe('bootLazy', () => {
  it('restores the live review and starts voice when both are wanted', async () => {
    const { bootLazy } = await import('./boot-lazy');
    bootLazy(true, true);
    await vi.waitFor(() => expect(start).toHaveBeenCalledTimes(1));
    expect(restore).toHaveBeenCalledTimes(1);
  });

  it('loads neither module when nothing is wanted', async () => {
    const { bootLazy } = await import('./boot-lazy');
    bootLazy(false, false);
    await Promise.resolve();
    expect(restore).not.toHaveBeenCalled();
    expect(start).not.toHaveBeenCalled();
  });

  it('starts voice without touching the live review on a phone', async () => {
    const { bootLazy } = await import('./boot-lazy');
    bootLazy(false, true);
    await vi.waitFor(() => expect(start).toHaveBeenCalledTimes(1));
    expect(restore).not.toHaveBeenCalled();
  });

  it('takes back what voice kept before a reload, in the main window only, without listening', async () => {
    const { bootLazy } = await import('./boot-lazy');
    localStorage.setItem('overseer.voice.kept', '1');
    bootLazy(false, false, false);
    await new Promise((r) => setTimeout(r));
    expect(restoreKept).not.toHaveBeenCalled();
    bootLazy(false, false);
    await vi.waitFor(() => expect(restoreKept).toHaveBeenCalledTimes(1));
    expect(start).not.toHaveBeenCalled();
  });
});
