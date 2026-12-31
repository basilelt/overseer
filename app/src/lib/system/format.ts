import { splitMinutes } from '../duration';
import type { SysAgent, SysMetric, SysPoint, SysSample } from './types';

import { level, worst, type Level } from '../severity';

import { basename } from '../paths';

import { SHORT_NAMES } from '../agents';

export const WINDOW_MS = 600_000;

const UNITS = ['B', 'KB', 'MB', 'GB', 'TB', 'PB'];

export function formatBytes(n: number | null | undefined): string {
  if (n == null || !Number.isFinite(n) || n < 0) return '—';
  let i = 0;
  let v = n;
  while (v >= 1024 && i < UNITS.length - 1) {
    v /= 1024;
    i++;
  }
  const s = i === 0 || v >= 10 ? String(Math.round(v)) : v.toFixed(1);
  return `${s} ${UNITS[i]}`;
}

export function formatRate(n: number | null | undefined): string {
  const b = formatBytes(n);
  return b === '—' ? b : `${b}/s`;
}

export function formatPct(n: number | null | undefined): string {
  if (n == null || !Number.isFinite(n)) return '—';
  return `${Math.round(n)}%`;
}

export function formatUptime(sec: number | null | undefined): string {
  if (sec == null || !Number.isFinite(sec) || sec < 0) return '—';
  const { d, h, m } = splitMinutes(Math.floor(sec / 60));
  if (d) return `${d}d ${h}h`;
  if (h) return `${h}h ${m}m`;
  return `${m}m`;
}

export function memPct(s: SysSample | null | undefined): number | null {
  const m = s?.mem;
  return m && m.total > 0 ? (m.used / m.total) * 100 : null;
}

export function cpuPct(s: SysSample | null | undefined): number | null {
  return s?.cpu?.total ?? null;
}

export function gpuPct(s: SysSample | null | undefined): number | null {
  const u = (s?.gpus ?? []).map((g) => g.util).filter((v): v is number => v != null);
  return u.length ? Math.max(...u) : null;
}

export function vramPct(s: SysSample | null | undefined): number | null {
  let used = 0;
  let total = 0;
  for (const g of s?.gpus ?? []) {
    if (g.vramUsed == null || g.vramTotal == null || g.vramTotal <= 0) continue;
    used += g.vramUsed;
    total += g.vramTotal;
  }
  return total > 0 ? (used / total) * 100 : null;
}

export function systemMetrics(s: SysSample | null | undefined, hidden?: readonly string[] | null): SysMetric[] {
  const off = new Set(hidden ?? []);
  const all: [SysMetric, number | null, boolean][] = [
    ['cpu', cpuPct(s), true],
    ['ram', memPct(s), true],
    ['gpu', gpuPct(s), gpuPct(s) != null],
    ['vram', vramPct(s), vramPct(s) != null],
  ];
  return all.filter(([id, , on]) => on && !off.has(id)).map(([id]) => id);
}

const LABELS: Record<SysMetric, string> = { cpu: 'CPU', ram: 'RAM', gpu: 'GPU', vram: 'VRAM' };

function metricValue(s: SysSample | null | undefined, m: SysMetric): number | null {
  return m === 'cpu' ? cpuPct(s) : m === 'ram' ? memPct(s) : m === 'gpu' ? gpuPct(s) : vramPct(s);
}

const SHORT: Record<SysMetric, string> = { cpu: 'C', ram: 'R', gpu: 'G', vram: 'V' };

export function chipText(s: SysSample | null | undefined, hidden?: readonly string[] | null, compact = false): string | null {
  if (!s?.supported) return null;
  const shown = systemMetrics(s, hidden);
  const names = compact ? SHORT : LABELS;
  return shown.length ? shown.map((m) => `${names[m]} ${formatPct(metricValue(s, m))}`).join(' · ') : null;
}

export function chipLevel(s: SysSample | null | undefined, hidden?: readonly string[] | null): Level {
  return worst(systemMetrics(s, hidden).map((m) => level(metricValue(s, m))));
}

export const SYSTEM_METRICS: readonly SysMetric[] = ['cpu', 'ram', 'gpu', 'vram'];

export function allSystemHidden(hidden?: readonly string[] | null): boolean {
  return SYSTEM_METRICS.every((m) => (hidden ?? []).includes(m));
}

export function wantsGpu(hidden?: readonly string[] | null): boolean {
  return !(hidden?.includes('gpu') && hidden.includes('vram'));
}

export function toggleSystemHidden(hidden: string[] | null | undefined, id: string): string[] {
  const next = new Set(hidden ?? []);
  if (!next.delete(id)) next.add(id);
  return [...next].sort();
}

export function niceMax(max: number): number {
  if (!Number.isFinite(max) || max <= 0) return 1;
  const p = 10 ** Math.floor(Math.log10(max));
  const f = max / p;
  const step = f <= 1 ? 1 : f <= 2 ? 2 : f <= 5 ? 5 : 10;
  return step * p;
}

export interface Series {
  values: (number | null)[];
  times: number[];
}

export interface ChartBox {
  width: number;
  height: number;
  max: number;
  t1: number;
  span?: number;
  gapMs?: number;
}

export function chartPaths(s: Series, box: ChartBox): { line: string; area: string } {
  const span = box.span ?? WINDOW_MS;
  const t0 = box.t1 - span;
  const gap = box.gapMs ?? 6000;
  const max = box.max > 0 ? box.max : 1;
  const x = (t: number) => ((t - t0) / span) * box.width;
  const y = (v: number) => box.height - (Math.min(Math.max(v, 0), max) / max) * box.height;
  const r = (n: number) => Math.round(n * 10) / 10;
  let line = '';
  let area = '';
  let run: [number, number][] = [];
  const flush = () => {
    if (run.length) {
      line += run.map(([a, b], i) => `${i ? 'L' : 'M'}${r(a)},${r(b)}`).join('');
      area += `M${r(run[0][0])},${box.height}` + run.map(([a, b]) => `L${r(a)},${r(b)}`).join('') + `L${r(run[run.length - 1][0])},${box.height}Z`;
    }
    run = [];
  };
  let prevT: number | null = null;
  for (let i = 0; i < s.values.length; i++) {
    const v = s.values[i];
    const t = s.times[i];
    if (t < t0) continue;
    if (v == null || !Number.isFinite(v) || (prevT != null && t - prevT > gap)) flush();
    if (v != null && Number.isFinite(v)) run.push([x(t), y(v)]);
    prevT = t;
  }
  flush();
  return { line, area };
}

export function mergeHistory(prev: SysPoint[], add: SysPoint[], now: number, windowMs = WINDOW_MS): SysPoint[] {
  if (!add.length) return prev.length && prev[0].t < now - windowMs ? prev.filter((p) => p.t >= now - windowMs) : prev;
  const last = prev.length ? prev[prev.length - 1].t : -Infinity;
  const fresh = add.filter((p) => p.t > last);
  const out = add[0].t <= last ? [...prev.filter((p) => p.t < add[0].t), ...add] : [...prev, ...fresh];
  return out.filter((p) => p.t >= now - windowMs);
}


export function agentLabel(a: Pick<SysAgent, 'agent' | 'cwd' | 'title'>, inWord = 'in'): string {
  const name = a.agent ? (SHORT_NAMES[a.agent] ?? a.agent.charAt(0).toUpperCase() + a.agent.slice(1)) : a.title || SHORT_NAMES.shell;
  return a.cwd ? `${name} ${inWord} ${basename(a.cwd)}` : name;
}
