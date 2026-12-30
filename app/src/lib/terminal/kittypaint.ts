import { MARKER, markerKey } from './kittycells';
import type { KittyGraphics } from './kitty';

type Cells = ReadonlyArray<{ codepoint: number; fg_r: number; fg_g: number; fg_b: number; bg_r: number; bg_g: number; bg_b: number }>;

interface Buffer {
  getLine(y: number): Cells | null;
  getViewport?(): Cells;
  update?(): unknown;
  getDimensions(): { cols: number; rows: number };
}

interface Provider {
  getScrollbackLine(offset: number): Cells | null;
  getScrollbackLength(): number;
}

interface Painter {
  canvas: { parentElement: HTMLElement | null; offsetLeft?: number; offsetTop?: number; after(node: Node): void } | null;
  metrics: { width: number; height: number };
  devicePixelRatio?: number;
  theme?: { background?: string };
}

type Proto = Record<string, unknown>;

const PATCHED = Symbol.for('overseer.kittyImages');
const sources = new WeakMap<object, { gfx: KittyGraphics; live?: () => unknown }>();
const empties = new WeakMap<object, { placed: number; viewportY: number; at: number; again: ReturnType<typeof setTimeout> | null; paint: () => void }>();
export const RESCAN_MS = 250;
const overlays = new WeakMap<object, { el: HTMLCanvasElement; width: number; height: number; drawn: boolean }>();

export function clearOverlay(renderer: object | null | undefined): void {
  const o = renderer ? overlays.get(renderer) : undefined;
  if (!o?.drawn) return;
  o.el.getContext('2d')?.clearRect(0, 0, o.el.width, o.el.height);
  o.drawn = false;
}

export function bindImages(renderer: object | null | undefined, gfx: KittyGraphics | null, live?: () => unknown): void {
  if (!renderer) return;
  if (gfx) return void sources.set(renderer, { gfx, live });
  sources.delete(renderer);
  const e = empties.get(renderer);
  if (e?.again) clearTimeout(e.again);
  empties.delete(renderer);
}

export function installKittyImages(mod: { CanvasRenderer?: { prototype: object } }): boolean {
  const p = mod.CanvasRenderer?.prototype as (Proto & { [PATCHED]?: boolean }) | undefined;
  if (!p || typeof p.render !== 'function') return false;
  if (p[PATCHED]) return true;
  p[PATCHED] = true;
  const render = p.render as (...a: unknown[]) => unknown;
  p.render = function (this: Painter, buf: Buffer, force: unknown, viewportY: unknown, provider: unknown, ...rest: unknown[]) {
    const out = render.call(this, buf, force, viewportY, provider, ...rest);
    const source = sources.get(this);
    if (source) {
      const paint = () => {
        try {
          // A resize or a new attach frees the buffer of an earlier frame; the one after it paints for itself.
          if (sources.get(this) === source && (!source.live || source.live() === buf)) paintUnlessEmpty(this, source.gfx, buf, typeof viewportY === 'number' ? viewportY : 0, (provider ?? null) as Provider | null, paint);
        } catch (e) {
          console.warn('kitty graphics: paint failed', e);
        }
      };
      paint();
    }
    return out;
  };
  return true;
}

// Every image that ever was on a terminal leaves its placement behind, and finding the images reads
// the whole screen, so a screen found without any is read again only now and then.
function paintUnlessEmpty(r: Painter, gfx: KittyGraphics, buf: Buffer, viewportY: number, sb: Provider | null, again: () => void): void {
  const last = empties.get(r);
  const wait = last && last.placed === gfx.placed && last.viewportY === viewportY ? last.at + RESCAN_MS - Date.now() : 0;
  if (last && wait > 0) {
    last.paint = again;
    last.again ??= setTimeout(() => {
      last.again = null;
      last.paint();
    }, wait);
    return;
  }
  if (last?.again) clearTimeout(last.again);
  paintImages(r, gfx, buf, viewportY, sb);
  if (overlays.get(r)?.drawn || !gfx.hasPlacements()) empties.delete(r);
  else empties.set(r, { placed: gfx.placed, viewportY, at: Date.now(), again: null, paint: again });
}

function overlayFor(r: Painter, cols: number, rows: number): { el: HTMLCanvasElement; ctx: CanvasRenderingContext2D; dpr: number } | null {
  const parent = r.canvas?.parentElement;
  if (!r.canvas || !parent || typeof document === 'undefined') return null;
  let o = overlays.get(r);
  if (!o) {
    const el = document.createElement('canvas');
    el.style.cssText = 'position:absolute;pointer-events:none;z-index:3;';
    if (getComputedStyle(parent).position === 'static') parent.style.position = 'relative';
    r.canvas.after(el);
    overlays.set(r, (o = { el, width: 0, height: 0, drawn: false }));
  }
  o.el.style.left = `${r.canvas.offsetLeft ?? 0}px`;
  o.el.style.top = `${r.canvas.offsetTop ?? 0}px`;
  const dpr = r.devicePixelRatio || 1;
  const w = Math.round(cols * r.metrics.width * dpr);
  const h = Math.round(rows * r.metrics.height * dpr);
  if (o.width !== w || o.height !== h) {
    o.width = o.el.width = w;
    o.height = o.el.height = h;
    o.el.style.width = `${cols * r.metrics.width}px`;
    o.el.style.height = `${rows * r.metrics.height}px`;
  }
  const ctx = o.el.getContext('2d');
  return ctx ? { el: o.el, ctx, dpr } : null;
}

const snap = (v: number, dpr: number) => Math.round(v * dpr) / dpr;

export function paintImages(r: Painter, gfx: KittyGraphics, buf: Buffer, viewportY: number, sb: Provider | null): void {
  const o = overlays.get(r);
  if (!gfx.hasPlacements()) {
    if (o?.drawn) {
      o.el.getContext('2d')?.clearRect(0, 0, o.el.width, o.el.height);
      o.drawn = false;
    }
    return;
  }
  const { cols, rows } = buf.getDimensions();
  const layer = overlayFor(r, cols, rows);
  if (!layer) return;
  const { ctx, dpr } = layer;
  const { width: cw, height: ch } = r.metrics;
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.clearRect(0, 0, cols * cw, rows * ch);
  ctx.imageSmoothingQuality = 'high';
  const top = Math.floor(viewportY);
  const length = sb ? sb.getScrollbackLength() : 0;
  const background = r.theme?.background ?? '#000';
  let any = false;
  let viewport: Cells | null = null;
  if (top < rows && buf.getViewport) {
    buf.update?.();
    viewport = buf.getViewport();
  }
  for (let y = 0; y < rows; y++) {
    let line: Cells | null;
    if (y < top) line = sb ? sb.getScrollbackLine(length - top + y) : null;
    else if (viewport) line = viewport.slice((y - top) * cols, (y - top + 1) * cols);
    else line = buf.getLine(y - top);
    if (!line) continue;
    for (let x = 0; x < line.length; x++) {
      if (line[x].codepoint !== MARKER) continue;
      const key = markerKey(line[x]);
      const row = line[x].bg_r;
      const col0 = (line[x].bg_g << 8) | line[x].bg_b;
      let end = x + 1;
      while (end < line.length && line[end].codepoint === MARKER && markerKey(line[end]) === key && line[end].bg_r === row && ((line[end].bg_g << 8) | line[end].bg_b) === col0 + (end - x)) end++;
      any = true;
      const x0 = snap(x * cw, dpr);
      const y0 = snap(y * ch, dpr);
      const rw = snap(end * cw, dpr) - x0;
      const rh = snap((y + 1) * ch, dpr) - y0;
      ctx.fillStyle = background;
      ctx.fillRect(x0, y0, rw, rh);
      const pl = gfx.placements.get(key);
      const image = pl && !pl.hidden ? gfx.images.get(pl.image) : undefined;
      if (pl && image?.bitmap) {
        gfx.touch(image);
        ctx.save();
        ctx.beginPath();
        ctx.rect(x0, y0, rw, rh);
        ctx.clip();
        ctx.drawImage(image.bitmap, (x - col0) * cw, (y - row) * ch, pl.fw * pl.cols * cw, pl.fh * pl.rows * ch);
        ctx.restore();
      }
      x = end - 1;
    }
  }
  overlays.get(r)!.drawn = any;
}
