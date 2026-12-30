import { afterEach, describe, expect, it, vi } from 'vitest';

const state = vi.hoisted(() => ({ client: null as object | null }));
vi.mock('../state.svelte', () => ({ app: state }));
vi.mock('./routes', () => ({ acpRoutes: vi.fn(() => ({ acpSessions: async () => [] })) }));

afterEach(() => {
  state.client = null;
});

describe('acpApi', () => {
  it('is null while there is no daemon client', async () => {
    const { acpApi } = await import('./api');
    expect(acpApi()).toBeNull();
  });

  it('builds the routes once per client', async () => {
    const { acpApi } = await import('./api');
    const { acpRoutes } = await import('./routes');
    state.client = {};
    const first = acpApi();
    expect(first).not.toBeNull();
    expect(acpApi()).toBe(first);
    expect(acpRoutes).toHaveBeenCalledTimes(1);
    state.client = {};
    expect(acpApi()).not.toBe(first);
  });
});
