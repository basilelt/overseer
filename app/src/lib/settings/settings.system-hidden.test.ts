import { describe, expect, it, vi } from 'vitest';

async function load(stored: object | null) {
  vi.resetModules();
  vi.stubGlobal('localStorage', { getItem: () => (stored ? JSON.stringify(stored) : null), setItem: () => {} });
  return import('./settings.svelte');
}

describe('system hidden setting', () => {
  it('shows every metric by default', async () => {
    expect((await load(null)).settings.systemHidden).toEqual([]);
  });

  it('keeps a saved hidden list', async () => {
    expect((await load({ systemHidden: ['gpu', 'vram'] })).settings.systemHidden).toEqual(['gpu', 'vram']);
  });

  it('drops entries that are not strings', async () => {
    expect((await load({ systemHidden: ['gpu', 3, null] })).settings.systemHidden).toEqual(['gpu']);
  });

  it('falls back to an empty list when the saved value is not a list', async () => {
    const { DEFAULT_SETTINGS, settings } = await load({ systemHidden: 'gpu' });
    expect(settings.systemHidden).toEqual(DEFAULT_SETTINGS.systemHidden);
    expect(settings.systemHidden).toEqual([]);
  });
});
