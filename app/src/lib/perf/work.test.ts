import { describe, expect, it } from 'vitest';
import { countWork, counted, cpuRatio, growth } from './work';

const nums = (n: number) => Array.from({ length: n }, (_, i) => i);

// Blind spot: plain index loops over arrays the code builds itself are not counted (e.g. the
// lane scans in git/layout.ts); they stay bounded by the counted indexOf calls beside them.
describe('work counter', () => {
  it('counts nothing outside a measured run and restores the built-ins afterwards', () => {
    const find = Array.prototype.find;
    const indexOf = String.prototype.indexOf;
    const a = nums(10);
    expect(countWork(() => void a.find((x) => x === 9))).toBe(10);
    expect(Array.prototype.find).toBe(find);
    expect(String.prototype.indexOf).toBe(indexOf);
    expect(countWork(() => {})).toBe(0);
  });

  it('counts string searches by the distance they scan, not by the length of the text', () => {
    const text = `${'x'.repeat(10_000)} tail`;
    const near = countWork(() => void text.lastIndexOf(' ', text.length));
    expect(near).toBeLessThan(10);
    expect(countWork(() => void text.indexOf('zzz'))).toBeGreaterThan(10_000);
    expect(countWork(() => void text.slice(0, 5))).toBe(6);
    expect(countWork(() => void /a/.test('a'))).toBeGreaterThan(0);
    expect(countWork(() => void 'abc'.charCodeAt(1))).toBe(1);
  });

  it('keeps the results of the patched string and regexp methods', () => {
    countWork(() => {
      expect('a b c'.lastIndexOf(' ')).toBe(3);
      expect('a b c'.includes('b')).toBe(true);
      expect('a b c'.startsWith('a b')).toBe(true);
      expect('a b c'.substring(2, 3)).toBe('b');
      expect(/b/.exec('abc')?.index).toBe(1);
    });
  });

  it('restores the built-ins when the measured run throws', () => {
    const map = Map.prototype.get;
    expect(() => countWork(() => { throw new Error('boom'); })).toThrow('boom');
    expect(Map.prototype.get).toBe(map);
  });

  it('keeps thisArg and the native TypeError on non-function callbacks, without counting itself', () => {
    const ctx = { seen: 0 };
    const m = new Map([[1, 1], [2, 2]]);
    const n = countWork(() => {
      m.forEach(function (this: typeof ctx) { this.seen++; }, ctx);
      [1, 2, 3].forEach(function (this: typeof ctx) { this.seen++; }, ctx);
    });
    expect(ctx.seen).toBe(5);
    expect(n).toBe(5);
    expect(() => countWork(() => new Map().forEach(42 as never))).toThrow(TypeError);
    expect(() => countWork(() => [1].forEach(42 as never))).toThrow(TypeError);
  });

  it('sees a linear scan per item as quadratic and one pass as linear', () => {
    const quad = (n: number) => () => { const a = nums(n); return () => void a.forEach((x) => a.indexOf(x)); };
    const lin = (n: number) => () => { const a = nums(n); return () => void a.forEach((x) => x + 1); };
    expect(growth(quad(100), quad(1000)).ratio).toBeGreaterThan(50);
    expect(growth(lin(100), lin(1000)).ratio).toBeLessThan(11);
  });

  it('counts for-of steps, Map lookups, string scans and reads on a counted input', () => {
    expect(countWork(() => { for (const x of nums(5)) void x; })).toBeGreaterThanOrEqual(5);
    expect(countWork(() => { const m = new Map([[1, 2]]); m.get(1); m.has(1); })).toBeGreaterThanOrEqual(2);
    expect(countWork(() => void 'a\nb\nc'.split('\n'))).toBe(6);
    const raw = { a: { b: 1 } };
    const o = counted(raw);
    expect(countWork(() => void o.a.b)).toBe(2);
    expect(counted(raw)).toBe(o);
  });
});


describe('cpu ratio', () => {
  it('passes linear work', () => {
    const lin = (n: number) => () => {
      let x = 0;
      for (let i = 0; i < n; i++) x += i ^ (i >> 3);
      return x;
    };
    expect(cpuRatio(lin(20_000), lin(200_000), 30)).toBeLessThan(30);
  });

  it('catches a quadratic loop', () => {
    const quad = (n: number) => () => {
      let x = 0;
      for (let i = 0; i < n; i++) for (let j = 0; j < n; j++) x += i ^ j;
      return x;
    };
    expect(cpuRatio(quad(100), quad(1000), 30, 3)).toBeGreaterThanOrEqual(30);
  });

  it('catches regex backtracking', () => {
    const back = (n: number) => () => void /^a*a*b/.test('a'.repeat(n));
    expect(cpuRatio(back(300), back(3000), 30, 3)).toBeGreaterThanOrEqual(30);
  });
});
