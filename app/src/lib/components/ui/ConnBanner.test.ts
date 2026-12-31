import { afterEach, describe, expect, it, vi } from 'vitest';

const store = new Map<string, string>();

async function rendered(demo: boolean, conn: object = { phase: 'reconnecting', attempt: 2 }) {
  store.clear();
  if (demo) store.set('overseer.demo', '1');
  vi.stubGlobal('localStorage', { getItem: (k: string) => store.get(k) ?? null, setItem: (k: string, v: string) => void store.set(k, v) });
  vi.resetModules();
  const { app } = await import('../../state.svelte');
  app.conn = { ...conn, target: { kind: 'local', label: 'Local' } } as typeof app.conn;
  const { render } = await import('svelte/server');
  const { default: ConnBanner } = await import('./ConnBanner.svelte');
  return render(ConnBanner, { props: {} }).body;
}

afterEach(() => vi.unstubAllGlobals());

describe('ConnBanner', () => {
  it('shows the reconnecting banner for a real server', async () => {
    expect(await rendered(false)).toContain('banner');
  });

  it('shows no server banner in the demo', async () => {
    expect(await rendered(true)).not.toContain('banner');
  });

  it('offers a restart for an installed server, but not while the update waits for the agents', async () => {
    const server = { running: '1.0.0', installed: '1.1.0', terms: 0, turns: 1, reason: '' };
    const offer = await rendered(false, { phase: 'connected', server });
    expect(offer).toContain('1 running agent will be interrupted');
    expect(offer).toContain('btn primary');
    const waits = await rendered(false, { phase: 'connected', server: { ...server, waiting: true } });
    expect(waits).toContain('waits for 1 running agent');
    expect(waits).not.toContain('btn primary');
  });
});
