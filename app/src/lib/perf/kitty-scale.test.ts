import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { DESKTOP_LIMITS, KittyGraphics, MARKER, type KittyHost } from '../terminal/kitty';
import { RESCAN_MS, bindImages, installKittyImages, paintImages } from '../terminal/kittypaint';

const enc = new TextEncoder();
const rgba = (w: number, h: number) => btoa('\x01'.repeat(w * h * 4));
const apc = (keys: string, data: string) => `\x1b_G${keys};${data}\x1b\\`;

function host(over: Partial<KittyHost> = {}): KittyHost {
  return { cell: () => ({ width: 8, height: 16 }), cols: () => 80, cursorX: () => 0, write: () => {}, reply: () => {}, replaying: () => false, changed: () => {}, ...over };
}

let decodes = 0;

beforeEach(() => {
  decodes = 0;
  vi.stubGlobal('createImageBitmap', async () => {
    decodes++;
    return { width: 1, height: 1, close() {} };
  });
  vi.stubGlobal('ImageData', class {});
});
afterEach(() => vi.unstubAllGlobals());

describe('kitty graphics work', () => {
  it('forwards output without graphics as the same chunks, at any volume', () => {
    for (const n of [100, 1000]) {
      const g = new KittyGraphics(host());
      const chunk = enc.encode('\x1b[31mline of text\x1b[0m\r\n'.repeat(50));
      let out = 0;
      let same = 0;
      for (let i = 0; i < n; i++)
        g.feed(chunk, (c) => {
          out++;
          if (c === chunk) same++;
        });
      expect(out).toBe(n);
      expect(same).toBe(n);
    }
  });

  it('draws a bounded number of cells for one chunk of output, live or replayed', () => {
    const image = apc('a=t,f=32,s=1,v=1,i=1,q=2', rgba(1, 1));
    const put = apc('a=p,i=1,c=50,r=20,q=2', '');
    const limits = { ...DESKTOP_LIMITS, cells: 10_000 };
    for (const replaying of [false, true]) {
      let written = 0;
      let live = !replaying;
      const g = new KittyGraphics(host({ replaying: () => !live, more: () => false, write: (d) => void (written += d.length) }), limits);
      const flood = enc.encode(image + put.repeat(500));
      g.feed(flood, () => {});
      const cap = limits.cells * (replaying ? 8 : 1);
      expect(g.placements.size).toBe(cap / 1000);
      const once = written;
      g.feed(enc.encode(put.repeat(10)), () => {});
      if (replaying) expect(written).toBe(once);
      live = true;
      g.feed(enc.encode(put), () => {});
      expect(written).toBeGreaterThan(once);
    }
  });

  it('draws the images of an ordinary history again at every attach', () => {
    let replaying = false;
    const g = new KittyGraphics(host({ replaying: () => replaying }), { ...DESKTOP_LIMITS, cells: 10_000 });
    const image = apc('a=t,f=32,s=1,v=1,i=1,q=2', rgba(1, 1));
    g.feed(enc.encode(image + apc('a=p,i=1,c=50,r=20,q=2', '').repeat(500)), () => {});
    replaying = true;
    for (let i = 0; i < 20; i++) {
      g.reset();
      g.feed(enc.encode(image + apc('a=p,i=1,c=40,r=25,q=2', '').repeat(20)), () => {});
      expect(g.placements.size).toBe(20);
    }
  });

  it('keeps drawing an animation that never leaves the replay', () => {
    vi.useFakeTimers();
    try {
      const g = new KittyGraphics(host({ cols: () => 100, replaying: () => true }));
      g.feed(enc.encode(apc('a=t,f=32,s=1,v=1,i=1,q=2', rgba(1, 1))), () => {});
      for (let i = 1; i <= 1500; i++) {
        vi.advanceTimersByTime(40);
        g.feed(enc.encode(apc('a=p,i=1,c=100,r=30,q=2', '')), () => {});
        expect(g.placements.size).toBe(i);
      }
    } finally {
      vi.useRealTimers();
    }
  });

  it('tells the program when an image it sent and drew at once did not fit', async () => {
    const reply = vi.fn();
    const g = new KittyGraphics(host({ reply }), { ...DESKTOP_LIMITS, cells: 100 });
    g.feed(enc.encode(apc('a=T,f=32,s=1,v=1,i=7,c=50,r=50', rgba(1, 1))), () => {});
    await vi.waitFor(() => expect(reply).toHaveBeenCalled());
    expect(reply.mock.calls[0][0]).toContain('i=7;ENOMEM');
  });

  it('decodes each kept image once and keeps memory under the cap as the number of images grows', async () => {
    const limits = { ...DESKTOP_LIMITS, total: 64 * 64 * 4 * 8 };
    const peaks: number[] = [];
    for (const n of [20, 200]) {
      decodes = 0;
      const g = new KittyGraphics(host(), limits);
      let peak = 0;
      for (let i = 1; i <= n; i++) {
        g.feed(enc.encode(apc(`a=T,f=32,s=64,v=64,i=${i},q=2`, rgba(64, 64))), () => {});
        peak = Math.max(peak, g.totalBytes());
      }
      await vi.waitFor(() => expect([...g.images.values()].every((i) => i.bitmap)).toBe(true));
      expect(decodes).toBeLessThanOrEqual(n);
      peaks.push(peak);
      expect(g.images.size).toBeLessThanOrEqual(8);
      expect(g.placements.size).toBe(n);
    }
    expect(peaks[1]).toBeLessThanOrEqual(limits.total);
    expect(peaks[1]).toBe(peaks[0]);
  });

  it('paints a frame by reading each visible row once, whatever the number of placements', () => {
    const reads: number[] = [];
    for (const placements of [10, 1000]) {
      const g = new KittyGraphics(host());
      g.images.set(1, { id: 1, width: 8, height: 16, bytes: 512, bitmap: { close() {} } as unknown as ImageBitmap, used: 0 });
      for (let k = 1; k <= placements; k++) g.placements.set(k, { image: 1, cols: 1, rows: 1, fw: 1, fh: 1, hidden: false });
      let n = 0;
      const row = Array.from({ length: 80 }, (_, x) => ({ codepoint: x === 0 ? MARKER : 32, fg_r: 0, fg_g: 0, fg_b: 1, bg_r: 0, bg_g: 0, bg_b: 0 }));
      const ctx = new Proxy({}, { get: () => () => {}, set: () => true });
      vi.stubGlobal('document', { createElement: () => ({ style: {}, getContext: () => ctx, after() {} }) });
      vi.stubGlobal('getComputedStyle', () => ({ position: 'relative' }));
      const renderer = { canvas: { parentElement: { style: {} }, after() {} }, metrics: { width: 8, height: 16 } };
      const buf = {
        getLine: () => (n++, row),
        getDimensions: () => ({ cols: 80, rows: 40 }),
      };
      paintImages(renderer as never, g, buf as never, 0, null);
      reads.push(n);
    }
    expect(reads).toEqual([40, 40]);
  });

  it('does no row reads and no canvas work when there are no images', () => {
    const g = new KittyGraphics(host());
    const create = vi.fn();
    vi.stubGlobal('document', { createElement: create });
    const getLine = vi.fn();
    for (let i = 0; i < 100; i++) paintImages({ canvas: null, metrics: { width: 8, height: 16 } } as never, g, { getLine, getDimensions: () => ({ cols: 80, rows: 40 }) } as never, 0, null);
    expect(getLine).not.toHaveBeenCalled();
    expect(create).not.toHaveBeenCalled();
  });

  it('writes the reserved cells in proportion to the image area', () => {
    const sizes: number[] = [];
    for (const side of [32, 320]) {
      let bytes = 0;
      const g = new KittyGraphics(host({ write: (b) => (bytes += b.length) }));
      g.feed(enc.encode(apc(`a=T,f=32,s=${side},v=${side},i=1,q=2`, rgba(side, side))), () => {});
      sizes.push(bytes);
    }
    const ratio = sizes[1] / sizes[0];
    expect(ratio).toBeLessThan(100 * 1.5);
    expect(ratio).toBeGreaterThan(100 * 0.5);
  });

  it('scans nothing after the images are deleted, cleared or the option goes off', () => {
    const ctx = new Proxy({}, { get: () => () => {}, set: () => true });
    vi.stubGlobal('document', { createElement: () => ({ style: {}, getContext: () => ctx, after() {} }) });
    vi.stubGlobal('getComputedStyle', () => ({ position: 'relative' }));
    const cell = { codepoint: 32, fg_r: 0, fg_g: 0, fg_b: 0, bg_r: 0, bg_g: 0, bg_b: 0 };
    const stops: [string, (g: KittyGraphics) => void][] = [
      ['delete all', (g) => g.feed(enc.encode(apc('a=d,d=A', '')), () => {})],
      ['clear', (g) => g.clear()],
      ['reset', (g) => g.reset()],
    ];
    for (const [name, stop] of stops) {
      const g = new KittyGraphics(host());
      g.images.set(1, { id: 1, width: 8, height: 16, bytes: 512, bitmap: null, used: 0 });
      g.placements.set(1, { image: 1, cols: 1, rows: 1, fw: 1, fh: 1, hidden: false });
      const renderer = { canvas: { parentElement: { style: {} }, after() {} }, metrics: { width: 8, height: 16 } };
      const getViewport = vi.fn(() => Array.from({ length: 80 * 24 }, () => cell));
      const b = { getViewport, getLine: vi.fn(), getDimensions: () => ({ cols: 80, rows: 24 }) } as never;
      paintImages(renderer as never, g, b, 0, null);
      expect(getViewport, name).toHaveBeenCalledTimes(1);
      stop(g);
      for (let i = 0; i < 50; i++) paintImages(renderer as never, g, b, 0, null);
      expect(getViewport, name).toHaveBeenCalledTimes(1);
    }
  });

  it('reads the screen once per paint, not once per row', () => {
    const g = new KittyGraphics(host());
    g.images.set(1, { id: 1, width: 8, height: 16, bytes: 512, bitmap: null, used: 0 });
    g.placements.set(1, { image: 1, cols: 1, rows: 1, fw: 1, fh: 1, hidden: false });
    const ctx = new Proxy({}, { get: () => () => {}, set: () => true });
    vi.stubGlobal('document', { createElement: () => ({ style: {}, getContext: () => ctx, after() {} }) });
    vi.stubGlobal('getComputedStyle', () => ({ position: 'relative' }));
    const renderer = { canvas: { parentElement: { style: {} }, after() {} }, metrics: { width: 8, height: 16 } };
    const cell = { codepoint: 32, fg_r: 0, fg_g: 0, fg_b: 0, bg_r: 0, bg_g: 0, bg_b: 0 };
    for (const rows of [20, 200]) {
      const getViewport = vi.fn(() => Array.from({ length: 80 * rows }, () => cell));
      const getLine = vi.fn();
      paintImages(renderer as never, g, { getViewport, getLine, getDimensions: () => ({ cols: 80, rows }) } as never, 0, null);
      expect(getViewport).toHaveBeenCalledTimes(1);
      expect(getLine).not.toHaveBeenCalled();
    }
  });
});

describe('painting once the images are gone from the screen', () => {
  it('reads the screen a few times a second however often it is painted, finds an image that comes back, and never reads a freed screen', () => {
    vi.useFakeTimers();
    vi.stubGlobal('getComputedStyle', () => ({ position: 'relative' }));
    const draws: string[] = [];
    const ctx = new Proxy({}, { get: (_, op: string) => (...a: unknown[]) => void (op === 'drawImage' && draws.push(op), a), set: () => true });
    vi.stubGlobal('document', { createElement: () => ({ style: {}, getContext: () => ctx }) });
    try {
      const mod = { CanvasRenderer: { prototype: { render: () => {} } } };
      installKittyImages(mod);
      const render = mod.CanvasRenderer.prototype.render as (...a: unknown[]) => void;
      const g = new KittyGraphics(host());
      g.images.set(1, { id: 1, width: 8, height: 16, bytes: 1, bitmap: { close() {} } as unknown as ImageBitmap, used: 0 });
      g.placements.set(5, { image: 1, cols: 1, rows: 1, fw: 1, fh: 1, hidden: false });
      const blank = { codepoint: 32, fg_r: 0, fg_g: 0, fg_b: 0, bg_r: 0, bg_g: 0, bg_b: 0 };
      let first: typeof blank = blank;
      const getViewport = vi.fn(() => [first, ...Array(79).fill(blank)]);
      const buf = { getViewport, getLine: () => null, getDimensions: () => ({ cols: 80, rows: 1 }) };
      const renderer = { canvas: { parentElement: { style: {} }, after() {} }, metrics: { width: 8, height: 16 } };
      bindImages(renderer, g);
      const paints = (n: number) => {
        getViewport.mockClear();
        for (let i = 0; i < n; i++) {
          render.call(renderer, buf, false, 0, null);
          vi.advanceTimersByTime(1000 / n);
        }
        return getViewport.mock.calls.length;
      };
      const few = paints(20);
      const many = paints(200);
      expect(few).toBeLessThanOrEqual(1000 / RESCAN_MS + 2);
      expect(many).toBeLessThanOrEqual(1000 / RESCAN_MS + 2);
      vi.advanceTimersByTime(RESCAN_MS);
      getViewport.mockClear();
      vi.advanceTimersByTime(60_000);
      expect(getViewport).not.toHaveBeenCalled();

      render.call(renderer, buf, false, 0, null);
      first = { ...blank, codepoint: MARKER, ...{ fg_b: 5 } };
      render.call(renderer, buf, false, 0, null);
      vi.advanceTimersByTime(RESCAN_MS);
      expect(draws.length).toBe(1);
      expect(paints(20)).toBe(20);

      first = blank;
      let live: object = buf;
      bindImages(renderer, g, () => live);
      render.call(renderer, buf, false, 0, null);
      render.call(renderer, buf, false, 0, null);
      getViewport.mockClear();
      live = {};
      g.placed++;
      vi.advanceTimersByTime(RESCAN_MS);
      expect(getViewport).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });
});
