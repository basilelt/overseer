import { afterEach, describe, expect, it, vi } from 'vitest';

const restore = vi.fn();
const start = vi.fn();
vi.mock('./git/live-actions', () => ({ restoreLiveReview: restore }));
vi.mock('./voice/voice.svelte', () => ({ voice: { start } }));

afterEach(() => vi.clearAllMocks());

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
});
