import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { KittyGraphics, MARKER, type KittyHost } from './kitty';
import { bindImages, installKittyImages, paintImages } from './kittypaint';

interface Call {
  op: string;
  args: unknown[];
}

function fakeCanvas() {
  const calls: Call[] = [];
  const ctx = new Proxy(
    {},
    {
      get: (_t, op: string) => (op === 'canvas' ? null : (...args: unknown[]) => void calls.push({ op, args })),
      set: (_t, op: string, v) => {
        calls.push({ op: `set ${op}`, args: [v] });
        return true;
      },
    },
  );
  const el = { width: 0, height: 0, style: { cssText: '' } as Record<string, string>, getContext: vi.fn(() => ctx), after: vi.fn() };
  return { el, calls };
}

function cell(codepoint: number, key = 0, row = 0, col = 0) {
  return { codepoint, fg_r: (key >> 16) & 255, fg_g: (key >> 8) & 255, fg_b: key & 255, bg_r: row, bg_g: col >> 8, bg_b: col & 255 };
}

const blank = cell(32);

function line(...cells: ReturnType<typeof cell>[]) {
  return [...cells, ...Array.from({ length: 10 - cells.length }, () => blank)];
}

function setup() {
  const canvas = fakeCanvas();
  const parent = { style: { position: '' } as Record<string, string> };
  vi.stubGlobal('document', { createElement: vi.fn(() => canvas.el) });
  vi.stubGlobal('getComputedStyle', () => ({ position: 'static' }));
  const renderer = { canvas: { parentElement: parent, after: vi.fn() }, metrics: { width: 8, height: 16 }, devicePixelRatio: 2, theme: { background: '#101010' } };
  const host: KittyHost = { cell: () => ({ width: 8, height: 16 }), cols: () => 10, cursorX: () => 0, write: () => {}, reply: () => {}, replaying: () => false, changed: () => {} };
  const gfx = new KittyGraphics(host);
  return { canvas, parent, renderer, gfx };
}

const bitmap = { close: vi.fn() } as unknown as ImageBitmap;

function seed(gfx: KittyGraphics, key: number, cols = 3, rows = 2, hidden = false) {
  gfx.images.set(1, { id: 1, width: 24, height: 32, bytes: 3072, bitmap, used: 0 });
  gfx.placements.set(key, { image: 1, cols, rows, fw: 1, fh: 1, hidden });
}

const buf = (lines: ReturnType<typeof line>[]) => ({ getLine: (y: number) => lines[y] ?? null, getDimensions: () => ({ cols: 10, rows: lines.length }) });

beforeEach(() => vi.stubGlobal('document', {}));
afterEach(() => vi.unstubAllGlobals());

describe('paintImages', () => {
  it('draws the image slice of each run of marker cells', () => {
    const { canvas, renderer, gfx, parent } = setup();
    seed(gfx, 5);
    const m = (c: number, r: number) => cell(MARKER, 5, r, c);
    paintImages(renderer as never, gfx, buf([line(blank, m(0, 0), m(1, 0), m(2, 0)), line(blank, m(0, 1), m(1, 1), m(2, 1))]), 0, null);
    const draws = canvas.calls.filter((c) => c.op === 'drawImage');
    expect(draws).toHaveLength(2);
    expect(draws[0].args).toEqual([bitmap, 8, 0, 24, 32]);
    expect(draws[1].args).toEqual([bitmap, 8, 0, 24, 32]);
    expect(parent.style.position).toBe('relative');
    expect(canvas.el.width).toBe(160);
    expect(canvas.el.height).toBe(64);
  });

  it('fills cells whose image is gone with the background and draws nothing', () => {
    const { canvas, renderer, gfx } = setup();
    seed(gfx, 5);
    gfx.images.clear();
    paintImages(renderer as never, gfx, buf([line(cell(MARKER, 5, 0, 0))]), 0, null);
    expect(canvas.calls.some((c) => c.op === 'drawImage')).toBe(false);
    expect(canvas.calls.some((c) => c.op === 'fillRect')).toBe(true);
    expect(canvas.calls).toContainEqual({ op: 'set fillStyle', args: ['#101010'] });
  });

  it('does not draw an unknown key', () => {
    const { canvas, renderer, gfx } = setup();
    seed(gfx, 5);
    paintImages(renderer as never, gfx, buf([line(cell(MARKER, 9))]), 0, null);
    expect(canvas.calls.some((c) => c.op === 'drawImage')).toBe(false);
  });

  it('neither scans nor draws once every placement is hidden', () => {
    const { renderer, gfx } = setup();
    seed(gfx, 5, 3, 2, true);
    const b = buf([line(cell(MARKER, 5))]);
    const spy = vi.spyOn(b, 'getLine');
    paintImages(renderer as never, gfx, b, 0, null);
    expect(spy).not.toHaveBeenCalled();
  });

  it('splits a run when the placement columns stop being consecutive', () => {
    const { canvas, renderer, gfx } = setup();
    seed(gfx, 5);
    paintImages(renderer as never, gfx, buf([line(cell(MARKER, 5, 0, 0), cell(MARKER, 5, 0, 2))]), 0, null);
    expect(canvas.calls.filter((c) => c.op === 'drawImage')).toHaveLength(2);
  });

  it('reads rows above the screen from the scrollback when scrolled back', () => {
    const { canvas, renderer, gfx } = setup();
    seed(gfx, 5);
    const history = [line(cell(MARKER, 5, 0, 0)), line(), line()];
    const sb = { getScrollbackLine: vi.fn((i: number): ReturnType<typeof line> | null => history[i] ?? null), getScrollbackLength: () => 3 };
    paintImages(renderer as never, gfx, buf([line(), line()]), 1, sb);
    expect(sb.getScrollbackLine).toHaveBeenCalledWith(2);
    expect(canvas.calls.filter((c) => c.op === 'drawImage')).toHaveLength(0);
    sb.getScrollbackLine.mockImplementation((i: number) => (i === 2 ? line(cell(MARKER, 5, 1, 0)) : null));
    paintImages(renderer as never, gfx, buf([line(), line()]), 1, sb);
    const [draw] = canvas.calls.filter((c) => c.op === 'drawImage');
    expect(draw.args[2]).toBe(-16);
  });

  it('clears the overlay once when the last placement goes away', () => {
    const { canvas, renderer, gfx } = setup();
    seed(gfx, 5);
    paintImages(renderer as never, gfx, buf([line(cell(MARKER, 5))]), 0, null);
    gfx.reset();
    canvas.calls.length = 0;
    paintImages(renderer as never, gfx, buf([line()]), 0, null);
    paintImages(renderer as never, gfx, buf([line()]), 0, null);
    expect(canvas.calls.filter((c) => c.op === 'clearRect')).toHaveLength(1);
  });

  it('does not read a single row while there are no placements', () => {
    const { renderer, gfx } = setup();
    const b = buf([line()]);
    const spy = vi.spyOn(b, 'getLine');
    paintImages(renderer as never, gfx, b, 0, null);
    expect(spy).not.toHaveBeenCalled();
    expect(document.createElement).not.toHaveBeenCalled();
  });

  it('does nothing without a canvas parent', () => {
    const { renderer, gfx } = setup();
    seed(gfx, 5);
    (renderer.canvas as { parentElement: unknown }).parentElement = null;
    expect(() => paintImages(renderer as never, gfx, buf([line(cell(MARKER, 5))]), 0, null)).not.toThrow();
  });
});

describe('paintImages with a viewport', () => {
  it('reads the screen rows from one viewport copy', () => {
    const { canvas, renderer, gfx } = setup();
    seed(gfx, 5);
    const rows = [line(), line(cell(MARKER, 5, 1, 0))];
    const getViewport = vi.fn(() => rows.flat());
    const update = vi.fn();
    const getLine = vi.fn();
    paintImages(renderer as never, gfx, { getViewport, update, getLine, getDimensions: () => ({ cols: 10, rows: 2 }) } as never, 0, null);
    expect(getViewport).toHaveBeenCalledTimes(1);
    expect(update).toHaveBeenCalledTimes(1);
    expect(getLine).not.toHaveBeenCalled();
    expect(canvas.calls.filter((c) => c.op === 'drawImage')).toHaveLength(1);
  });
});

describe('installKittyImages', () => {
  it('paints after the renderer and is installed once', () => {
    const render = vi.fn(() => 'done');
    const mod = { CanvasRenderer: { prototype: { render } } };
    expect(installKittyImages(mod)).toBe(true);
    const patched = mod.CanvasRenderer.prototype.render;
    expect(installKittyImages(mod)).toBe(true);
    expect(mod.CanvasRenderer.prototype.render).toBe(patched);
    const { renderer, gfx, canvas } = setup();
    seed(gfx, 5);
    bindImages(renderer, gfx);
    const b = buf([line(cell(MARKER, 5))]);
    expect((patched as (...a: unknown[]) => unknown).call(renderer, b, true, 0, null)).toBe('done');
    expect(render).toHaveBeenCalledTimes(1);
    expect(canvas.calls.some((c) => c.op === 'drawImage')).toBe(true);
    bindImages(renderer, null);
    canvas.calls.length = 0;
    (patched as (...a: unknown[]) => unknown).call(renderer, b, true, 0, null);
    expect(canvas.calls).toEqual([]);
  });

  it('survives a paint that throws', () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    const mod = { CanvasRenderer: { prototype: { render: () => 1 } } };
    installKittyImages(mod);
    const { renderer, gfx } = setup();
    seed(gfx, 5);
    bindImages(renderer, gfx);
    const bad = { getLine: () => { throw new Error('boom'); }, getDimensions: () => ({ cols: 10, rows: 1 }) };
    expect((mod.CanvasRenderer.prototype.render as (...a: unknown[]) => unknown).call(renderer, bad, true, 0, null)).toBe(1);
    expect(warn).toHaveBeenCalled();
  });

  it('refuses a renderer it does not know', () => {
    expect(installKittyImages({})).toBe(false);
    expect(installKittyImages({ CanvasRenderer: { prototype: {} } })).toBe(false);
  });

  it('ignores a missing renderer when binding', () => {
    expect(() => bindImages(null, null)).not.toThrow();
  });
});
