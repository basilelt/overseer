import { describe, expect, it } from 'vitest';
import { loadLocale, setLocale } from '../i18n.svelte';
import { agentLabel, chartPaths, chipLevel, chipText, formatBytes, formatPct, formatRate, formatUptime, allSystemHidden, wantsGpu, gpuPct, mergeHistory, niceMax, systemMetrics, toggleSystemHidden, vramPct } from './format';
import { level } from '../severity';
import { mockSystem } from './mock';
import { systemSession } from './session';
import { st } from './strings';
import type { SysPoint, SysSample } from './types';

const sample = (cpu: number | null, used: number, total = 100): SysSample => ({
  t: 0,
  platform: 'linux',
  supported: true,
  cpu: { total: cpu, cores: [] },
  mem: { total, used, available: total - used, cached: 0, swapTotal: 0, swapUsed: 0 },
});

const pt = (t: number, cpu: number | null = 1): SysPoint => ({ t, cpu, memUsed: 0, memTotal: 1, swapUsed: 0, rx: 0, tx: 0, read: 0, write: 0 });

describe('thresholds', () => {
  it('turns amber at 80 and red at 95', () => {
    expect(level(null)).toBe('ok');
    expect(level(79.9)).toBe('ok');
    expect(level(80)).toBe('warn');
    expect(level(94.9)).toBe('warn');
    expect(level(95)).toBe('crit');
    expect(level(Number.NaN)).toBe('ok');
  });

  it('chip shows CPU and RAM and takes the worst level', () => {
    expect(chipText(sample(23.4, 61))).toBe('CPU 23% · RAM 61%');
    expect(chipLevel(sample(23, 61))).toBe('ok');
    expect(chipLevel(sample(85, 10))).toBe('warn');
    expect(chipLevel(sample(10, 96))).toBe('crit');
    expect(chipLevel(sample(90, 96))).toBe('crit');
    expect(chipText(sample(null, 50))).toBe('CPU — · RAM 50%');
    expect(chipText({ t: 0, platform: 'windows', supported: false })).toBeNull();
    expect(chipText(null)).toBeNull();
  });
});

describe('compact chip', () => {
  it('shortens the labels to one letter and keeps every shown metric', () => {
    expect(chipText(sample(23.4, 61), null, true)).toBe('C 23% · R 61%');
    expect(chipText(withGpus([gpu(8.2, 3.1 * GB, 10 * GB)]), null, true)).toBe('C 12% · R 40% · G 8% · V 31%');
    expect(chipText(withGpus([gpu(8.2, 3.1 * GB, 10 * GB)]), ['cpu'], true)).toBe('R 40% · G 8% · V 31%');
  });

  it('stays hidden when unsupported', () => {
    expect(chipText({ t: 0, platform: 'windows', supported: false }, null, true)).toBeNull();
  });
});

describe('formatting', () => {
  it('formats bytes, rates, percents and uptime', () => {
    expect(formatBytes(0)).toBe('0 B');
    expect(formatBytes(1023)).toBe('1023 B');
    expect(formatBytes(1536)).toBe('1.5 KB');
    expect(formatBytes(450 * 1024 ** 2)).toBe('450 MB');
    expect(formatBytes(16 * 1024 ** 3)).toBe('16 GB');
    expect(formatBytes(-1)).toBe('—');
    expect(formatRate(2048)).toBe('2.0 KB/s');
    expect(formatRate(undefined)).toBe('—');
    expect(formatPct(61.5)).toBe('62%');
    expect(formatUptime(59)).toBe('0m');
    expect(formatUptime(3 * 3600 + 120)).toBe('3h 2m');
    expect(formatUptime(2 * 86400 + 5 * 3600)).toBe('2d 5h');
  });

  it('labels agents by name and project folder', () => {
    expect(agentLabel({ agent: 'claude', cwd: '/home/me/src/overseer/', title: '' })).toBe('Claude in overseer');
    expect(agentLabel({ agent: 'aider', cwd: 'C:\\src\\web', title: '' }, 'dans')).toBe('Aider dans web');
    expect(agentLabel({ agent: 'vibe', cwd: '/w/site', title: '' })).toBe('Vibe in site');
    expect(agentLabel({ agent: null, cwd: '', title: 'zsh' })).toBe('zsh');
  });

  it('localizes its own strings', async () => {
    setLocale('fr');
    await loadLocale('fr');
    expect(st('procs', { n: 3 })).toBe('3 processus');
    setLocale('en');
    expect(st('procs', { n: 3 })).toBe('3 processes');
  });
});

describe('charts', () => {
  it('rounds the scale up to 1, 2 or 5 × 10^k', () => {
    expect(niceMax(0)).toBe(1);
    expect(niceMax(0.7)).toBe(1);
    expect(niceMax(13)).toBe(20);
    expect(niceMax(450)).toBe(500);
    expect(niceMax(5000)).toBe(5000);
    expect(niceMax(6001)).toBe(10000);
  });

  it('maps time to x and value to y, clamped to the box', () => {
    const p = chartPaths({ times: [0, 50, 100], values: [0, 50, 200] }, { width: 100, height: 10, max: 100, t1: 100, span: 100 });
    expect(p.line).toBe('M0,10L50,5L100,0');
    expect(p.area).toBe('M0,10L0,10L50,5L100,0L100,10Z');
  });

  it('breaks the line on nulls, gaps and drops points outside the window', () => {
    const p = chartPaths({ times: [-10, 0, 10, 20, 90, 100], values: [5, 1, null, 1, 1, 1] }, { width: 100, height: 10, max: 1, t1: 100, span: 100, gapMs: 30 });
    expect(p.line).toBe('M0,0M20,0M90,0L100,0');
    expect(chartPaths({ times: [], values: [] }, { width: 1, height: 1, max: 0, t1: 0 })).toEqual({ line: '', area: '' });
  });
});

describe('history', () => {
  it('appends new points, replaces overlap and trims the window', () => {
    const a = [pt(1000), pt(3000)];
    expect(mergeHistory(a, [pt(3000), pt(5000)], 5000).map((p) => p.t)).toEqual([1000, 3000, 5000]);
    expect(mergeHistory(a, [pt(2000, 9), pt(4000)], 4000).map((p) => [p.t, p.cpu])).toEqual([
      [1000, 1],
      [2000, 9],
      [4000, 1],
    ]);
    expect(mergeHistory(a, [], 700_000, 600_000).map((p) => p.t)).toEqual([]);
    expect(mergeHistory(a, [], 3000)).toBe(a);
  });

  it('mock daemon returns a full window, then only newer points', () => {
    const full = mockSystem('', 1_000_000);
    expect(full.history).toHaveLength(300);
    const last = full.history[full.history.length - 1].t;
    expect(mockSystem(`since=${last}`, 1_004_000).history.map((p) => p.t)).toEqual([last + 2000, last + 4000]);
  });

  it('session key only while connected', () => {
    const conn = { phase: 'connected' as const, target: { kind: 'ssh' as const, host: 'box', label: 'box' } };
    expect(systemSession(true, conn, true)).toBe('ssh:box');
    expect(systemSession(false, conn, true)).toBeNull();
    expect(systemSession(true, { ...conn, phase: 'reconnecting' }, true)).toBeNull();
  });
});

const GB = 1024 ** 3;
const withGpus = (gpus: SysSample['gpus']): SysSample => ({ ...sample(12, 40), gpus });
const gpu = (util: number | null, used: number | null, total: number | null, id = 'g0') => ({ id, vendor: 'nvidia' as const, name: `GPU ${id}`, util, vramUsed: used, vramTotal: total });

describe('gpu metrics', () => {
  it('takes the busiest gpu for utilisation and sums vram over gpus that report it', () => {
    const s = withGpus([gpu(8, 2 * GB, 8 * GB), gpu(30, 6 * GB, 8 * GB, 'g1'), gpu(null, null, null, 'g2')]);
    expect(gpuPct(s)).toBe(30);
    expect(vramPct(s)).toBe(50);
  });

  it('reports nothing without a gpu, with older daemons or with null readings', () => {
    expect(gpuPct(sample(1, 1))).toBeNull();
    expect(vramPct(sample(1, 1))).toBeNull();
    expect(gpuPct(withGpus([]))).toBeNull();
    expect(gpuPct(withGpus([gpu(null, null, null)]))).toBeNull();
    expect(vramPct(withGpus([gpu(5, 1, 0)]))).toBeNull();
    expect(gpuPct(null)).toBeNull();
  });

  it('chip lists cpu, ram, gpu and vram when a gpu is detected', () => {
    expect(chipText(withGpus([gpu(8.2, 3.1 * GB, 10 * GB)]))).toBe('CPU 12% · RAM 40% · GPU 8% · VRAM 31%');
  });

  it('chip omits gpu and vram silently without a gpu or without a reading', () => {
    expect(chipText(sample(23.4, 61))).toBe('CPU 23% · RAM 61%');
    expect(chipText(withGpus([]))).toBe('CPU 12% · RAM 40%');
    expect(chipText(withGpus([gpu(null, 2 * GB, 4 * GB)]))).toBe('CPU 12% · RAM 40% · VRAM 50%');
    expect(chipText(withGpus([gpu(10, null, null)]))).toBe('CPU 12% · RAM 40% · GPU 10%');
  });

  it('chip honours the hidden list and is empty when everything is hidden', () => {
    const s = withGpus([gpu(8, 3 * GB, 10 * GB)]);
    expect(chipText(s, ['cpu', 'vram'])).toBe('RAM 40% · GPU 8%');
    expect(chipText(s, ['cpu', 'ram', 'gpu', 'vram'])).toBeNull();
    expect(chipText(s, ['bogus'])).toBe('CPU 12% · RAM 40% · GPU 8% · VRAM 30%');
  });

  it('chip level only looks at the shown metrics', () => {
    const s = withGpus([gpu(97, 1 * GB, 10 * GB)]);
    expect(chipLevel(s)).toBe('crit');
    expect(chipLevel(s, ['gpu'])).toBe('ok');
    expect(chipLevel(withGpus([gpu(10, 9 * GB, 10 * GB)]), ['ram'])).toBe('warn');
    expect(chipLevel(s, ['cpu', 'ram', 'gpu', 'vram'])).toBe('ok');
  });

  it('lists the metrics a sample can show', () => {
    expect(systemMetrics(sample(1, 1))).toEqual(['cpu', 'ram']);
    expect(systemMetrics(withGpus([gpu(1, 1, 2)]), ['ram'])).toEqual(['cpu', 'gpu', 'vram']);
  });

  it('offers a gpu or vram row only when the host reports a reading for it', () => {
    expect(systemMetrics(withGpus([gpu(null, 1, 2)]), [])).toEqual(['cpu', 'ram', 'vram']);
    expect(systemMetrics(withGpus([gpu(5, null, null)]), [])).toEqual(['cpu', 'ram', 'gpu']);
    expect(systemMetrics(withGpus([gpu(null, null, null)]), [])).toEqual(['cpu', 'ram']);
    expect(systemMetrics(sample(1, 1), [])).toEqual(['cpu', 'ram']);
  });

  it('tells when every metric is hidden so the chip does not poll', () => {
    expect(allSystemHidden(['cpu', 'ram', 'gpu', 'vram'])).toBe(true);
    expect(allSystemHidden(['cpu', 'ram', 'gpu'])).toBe(false);
    expect([wantsGpu(), wantsGpu(['gpu']), wantsGpu(['vram']), wantsGpu(['gpu', 'vram'])]).toEqual([true, true, true, false]);
    expect(allSystemHidden(undefined)).toBe(false);
  });

  it('toggles a metric in the hidden list, sorted and without mutating', () => {
    const base = ['vram'];
    expect(toggleSystemHidden(base, 'cpu')).toEqual(['cpu', 'vram']);
    expect(toggleSystemHidden(['cpu', 'vram'], 'cpu')).toEqual(['vram']);
    expect(toggleSystemHidden(undefined, 'gpu')).toEqual(['gpu']);
    expect(base).toEqual(['vram']);
  });

  it('mock serves a gpu, its history and its per-process memory', () => {
    const r = mockSystem('', 1_000_000);
    expect(r.current?.gpus?.[0].name).toBe('NVIDIA GeForce RTX 4070');
    expect(r.current?.top?.gpu?.length).toBeGreaterThan(0);
    expect(r.history.every((p) => p.gpu != null && (p.vramTotal ?? 0) > 0)).toBe(true);
  });
});
