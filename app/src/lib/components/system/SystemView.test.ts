import { afterEach, beforeAll, describe, expect, it, vi } from 'vitest';
import type { SysSample } from '../../system/types';

async function rendered(opts: { hidden?: string[]; gpus?: boolean; mutate?: (s: SysSample) => void; chip?: boolean } = {}) {
  vi.resetModules();
  vi.stubGlobal('localStorage', {
    getItem: () => JSON.stringify({ systemHidden: opts.hidden ?? [] }),
    setItem: () => {},
  });
  const { render } = await import('svelte/server');
  const { app } = await import('../../state.svelte');
  const { system } = await import('../../system/monitor.svelte');
  const { mockSystem } = await import('../../system/mock');
  const r = mockSystem('', 1_000_000);
  if (opts.gpus === false) {
    delete r.current!.gpus;
    delete r.current!.top!.gpu;
  }
  opts.mutate?.(r.current!);
  app.connected = true;
  app.client = {} as never;
  app.conn = { ...app.conn, phase: 'connected' };
  system.current = r.current;
  system.history = r.history;
  const { default: Comp } = await import(opts.chip ? './SystemChip.svelte' : './SystemView.svelte');
  return render(Comp, { props: {} }).body;
}

beforeAll(async () => {
  await Promise.all([import('svelte/server'), import('./SystemView.svelte'), import('./SystemChip.svelte')]);
}, 60_000);

afterEach(() => vi.unstubAllGlobals());

describe('system view metrics', () => {
  it('shows the gpu and vram cards, the metrics dropdown and the top gpu memory when a gpu is detected', async () => {
    const h = await rendered();
    expect(h).toContain('data-tour="system-metrics"');
    expect(h).toMatch(/<span>GPU<\/span><span class="val/);
    expect(h).toMatch(/<span>VRAM<\/span><span class="val/);
    expect(h).toContain('NVIDIA GeForce RTX 4070');
    expect(h).toContain('Top GPU memory');
    expect(h).toContain('Xorg');
  });

  it('has no gpu card, no top gpu table and no gpu rows when no gpu is reported', async () => {
    const h = await rendered({ gpus: false });
    expect(h).not.toMatch(/<span>GPU<\/span><span class="val/);
    expect(h).not.toContain('Top GPU memory');
    expect(h).toMatch(/<span>CPU<\/span><span class="val/);
    expect(h).toMatch(/<span>Memory<\/span><span class="val/);
  });

  it('shows the top gpu memory with the vram metric, not the gpu one', async () => {
    expect(await rendered({ hidden: ['gpu'] })).toContain('Top GPU memory');
    expect(await rendered({ hidden: ['vram'] })).not.toContain('Top GPU memory');
  });

  it('hides the cards of hidden metrics', async () => {
    const h = await rendered({ hidden: ['cpu', 'gpu'] });
    expect(h).not.toMatch(/<span>CPU<\/span><span class="val/);
    expect(h).not.toMatch(/<span>GPU<\/span><span class="val/);
    expect(h).toContain('Top GPU memory');
    expect(h).toMatch(/<span>VRAM<\/span><span class="val/);
    expect(h).toMatch(/<span>Memory<\/span><span class="val/);
  });

  it('lists each gpu with its utilisation and vram when there are several', async () => {
    const h = await rendered({
      mutate: (s) => s.gpus!.push({ id: 'gpu1', vendor: 'amd', name: 'AMD Radeon 780M', util: 12, vramUsed: 1024 ** 3, vramTotal: 4 * 1024 ** 3 }),
    });
    expect(h).toMatch(/AMD Radeon 780M 12%/);
    expect(h).toMatch(/AMD Radeon 780M 1\.0 GB \/ 4\.0 GB/);
  });

  it('labels a sleeping gpu as asleep instead of reading it', async () => {
    const h = await rendered({ mutate: (s) => (s.gpus = [{ id: 'g', vendor: 'nvidia', name: 'GTX 1050 Ti', util: 0, vramUsed: null, vramTotal: null, asleep: true }]) });
    expect(h).toContain('GTX 1050 Ti · asleep');
    expect(h).not.toMatch(/<span>VRAM<\/span><span class="val/);
  });

  it('marks only the sleeping gpu of several as asleep', async () => {
    const h = await rendered({
      mutate: (s) => (s.gpus = [
        { id: 'a', vendor: 'amd', name: 'Radeon', util: 5, vramUsed: 1024 ** 3, vramTotal: 2 * 1024 ** 3 },
        { id: 'b', vendor: 'nvidia', name: 'GTX', util: 0, vramUsed: null, vramTotal: null, asleep: true },
      ]),
    });
    expect(h).toContain('GTX 0% · asleep');
    expect(h).not.toContain('Radeon 5% · asleep');
  });

  it('shows no gpu or vram card for a gpu whose readings are all null', async () => {
    const h = await rendered({ mutate: (s) => (s.gpus = [{ id: 'g', vendor: 'intel', name: 'Intel Arc', util: null, vramUsed: null, vramTotal: null }]) });
    expect(h).not.toContain('Intel Arc');
    expect(h).not.toMatch(/<span>GPU<\/span><span class="val/);
    expect(h).not.toMatch(/<span>VRAM<\/span><span class="val/);
  });
});

describe('system chip metrics', () => {
  it('shows gpu and vram next to cpu and ram', async () => {
    expect(await rendered({ chip: true })).toMatch(/CPU \d+% · RAM \d+% · GPU \d+% · VRAM \d+%/);
  });

  it('follows the hidden list', async () => {
    const h = await rendered({ chip: true, hidden: ['cpu', 'vram'] });
    expect(h).toMatch(/RAM \d+% · GPU \d+%/);
    expect(h).not.toMatch(/CPU \d/);
    expect(h).not.toContain('VRAM');
  });

  it('is absent when every metric is hidden', async () => {
    expect(await rendered({ chip: true, hidden: ['cpu', 'ram', 'gpu', 'vram'] })).not.toContain('chip');
  });
});
