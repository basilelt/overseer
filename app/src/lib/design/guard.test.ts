import { beforeAll, describe, expect, it } from 'vitest';
import { countViolations, isExempt, nextBaseline, overBudget, type Baseline, type Counts } from './guard';

interface Fs {
  readFileSync(path: URL, enc: 'utf8'): string;
  writeFileSync(path: URL, data: string): void;
  readdirSync(path: URL, opts: { recursive: true }): string[];
}
let fs: Fs;
beforeAll(async () => {
  const name: string = 'node:fs';
  fs = await import(/* @vite-ignore */ name);
});

const SRC = new URL('../../', import.meta.url);
const BASELINE = new URL('./baseline.json', import.meta.url);

function scan(): Record<string, Counts> {
  const out: Record<string, Counts> = {};
  for (const rel of fs.readdirSync(SRC, { recursive: true })) {
    if (!/\.(svelte|css)$/.test(rel)) continue;
    if (isExempt(rel)) continue;
    out[rel] = countViolations(rel, fs.readFileSync(new URL(rel, SRC), 'utf8'));
  }
  return out;
}

describe('design guard: counting', () => {
  it('counts hex, rgb and hsl colors in a style block only', () => {
    const src = '<div style="color:#fff"></div><style>a{color:#fff;background:rgb(0 0 0 / .1);border-color:hsl(1 2% 3%)}</style>';
    expect(countViolations('a.svelte', src).color).toBe(3);
  });

  it('ignores var(--token) usages and comments', () => {
    const src = '<style>/* #fff */ a{color:var(--text);font-size:var(--fs-sm);border-radius:var(--radius)}</style>';
    expect(countViolations('a.svelte', src)).toEqual({ color: 0, 'font-size': 0, radius: 0 });
  });

  it('counts raw px font sizes and radii but not percentages', () => {
    const src = '<style>a{font-size:12px;border-radius:4px}b{border-radius:50%}</style>';
    const c = countViolations('a.svelte', src);
    expect(c['font-size']).toBe(1);
    expect(c.radius).toBe(1);
  });

  it('scans whole css files', () => {
    expect(countViolations('x.css', 'a{color:#abc}').color).toBe(1);
  });

  it('exempts the token home', () => {
    expect(isExempt('app.css')).toBe(true);
    expect(isExempt('lib/theme/theme.ts')).toBe(true);
    expect(isExempt('lib/components/ui/Modal.svelte')).toBe(false);
  });

  it('reports a file over its allowance and passes a file within it', () => {
    const counts: Counts = { color: 2, 'font-size': 0, radius: 0 };
    expect(overBudget('f.svelte', counts, { 'f.svelte': { color: 2 } })).toEqual([]);
    expect(overBudget('f.svelte', counts, { 'f.svelte': { color: 1 } })).toHaveLength(1);
    expect(overBudget('new.svelte', counts, {})).toHaveLength(1);
  });

  it('builds a sorted baseline without empty entries', () => {
    const z: Counts = { color: 0, 'font-size': 0, radius: 0 };
    expect(nextBaseline({ 'b.svelte': { ...z, color: 1 }, 'a.svelte': z })).toEqual({ 'b.svelte': { color: 1 } });
  });
});

describe('design guard: repository', () => {
  it('has no raw colors, font sizes or radii beyond the ratchet baseline', () => {
    const found = scan();
    if ((import.meta.env as Record<string, string | undefined>).UPDATE_DESIGN_BASELINE) {
      fs.writeFileSync(BASELINE, JSON.stringify(nextBaseline(found), null, 2) + '\n');
    }
    const baseline = JSON.parse(fs.readFileSync(BASELINE, 'utf8')) as Baseline;
    const problems = Object.entries(found).flatMap(([rel, c]) => overBudget(rel, c, baseline));
    expect(problems).toEqual([]);
  });
});
