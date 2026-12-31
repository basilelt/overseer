import { reserve } from './kittycells';
import { Pen } from './kittypen';

export { MARKER, markerKey, reserve } from './kittycells';
const ESC = 0x1b;
const UNDERSCORE = 0x5f;
const BACKSLASH = 0x5c;
const G = 0x47;
const CAN = 0x18;
const SUB = 0x1a;
const MAX_DIM = 16384;
const MAX_ROWS = 255;
const REPLAY_CELLS = 8;
const REPLAY_WINDOW = 1000;
const HOLD_QUIET = 60;
const HOLD_BYTES = 4 << 20;
const TOO_MANY = 'too many images at once';

export interface KittyLimits {
  payload: number;
  waiting: number;
  image: number;
  total: number;
  placements: number;
  images: number;
  cells: number;
}

export const DESKTOP_LIMITS: KittyLimits = { payload: 24 << 20, waiting: 64 << 20, image: 32 << 20, total: 96 << 20, placements: 4096, images: 1024, cells: 250_000 };
export const PHONE_LIMITS: KittyLimits = { payload: 8 << 20, waiting: 24 << 20, image: 12 << 20, total: 32 << 20, placements: 1024, images: 256, cells: 100_000 };

export interface KittyHost {
  cell(): { width: number; height: number } | null;
  cols(): number;
  cursorX(): number;
  write(data: Uint8Array): void;
  reply(data: string): void;
  slot?(): (data?: string) => void;
  replaying(): boolean;
  /** Whether the replay goes on after these bytes; undefined when the daemon did not say. */
  more?(): boolean | undefined;
  changed(): void;
}

export interface KittyImage {
  id: number;
  width: number;
  height: number;
  bytes: number;
  bitmap: ImageBitmap | null;
  used: number;
}

export interface KittyPlacement {
  image: number;
  cols: number;
  rows: number;
  fw: number;
  fh: number;
  hidden: boolean;
}

type Keys = Record<string, string>;

type Held = { text: Uint8Array } | { keys: Keys; data: string };

interface Pending {
  keys: Keys;
  parts: string[];
  size: number;
}

const enum S {
  Normal,
  Esc,
  Intro,
  Body,
  BodyEsc,
  Discard,
  DiscardEsc,
}

const encoder = new TextEncoder();
const decoder = new TextDecoder();

export function parseKeys(header: string): Keys {
  const keys: Keys = {};
  if (!header) return keys;
  for (const pair of header.split(',')) {
    const eq = pair.indexOf('=');
    if (eq > 0) keys[pair.slice(0, eq)] = pair.slice(eq + 1);
  }
  return keys;
}

export function num(v: string | undefined, fallback = 0): number {
  if (v === undefined || v === '') return fallback;
  const n = Number(v);
  return Number.isInteger(n) && n >= 0 && n <= 0xffffffff ? n : fallback;
}

export function pngSize(b64: string): { width: number; height: number } | null {
  if (b64.length < 32) return null;
  let head: string;
  try {
    head = atob(b64.slice(0, 32));
  } catch {
    return null;
  }
  const sig = '\x89PNG\r\n\x1a\n';
  if (head.slice(0, 8) !== sig || head.slice(12, 16) !== 'IHDR') return null;
  const at = (i: number) => ((head.charCodeAt(i) << 24) | (head.charCodeAt(i + 1) << 16) | (head.charCodeAt(i + 2) << 8) | head.charCodeAt(i + 3)) >>> 0;
  return { width: at(16), height: at(20) };
}

export function b64Length(b64: string): number {
  const pad = b64.endsWith('==') ? 2 : b64.endsWith('=') ? 1 : 0;
  return Math.floor((b64.length * 3) / 4) - pad;
}

function fromBase64(b64: string): Uint8Array<ArrayBuffer> {
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

async function inflate(data: Uint8Array<ArrayBuffer>, limit: number): Promise<Uint8Array<ArrayBuffer>> {
  const reader = new Blob([data]).stream().pipeThrough(new DecompressionStream('deflate')).getReader();
  const parts: Uint8Array[] = [];
  let n = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    n += value.length;
    if (n > limit) {
      void reader.cancel();
      throw new Error('too much data');
    }
    parts.push(value);
  }
  return concat(parts, n) as Uint8Array<ArrayBuffer>;
}

function toRgba(raw: Uint8Array<ArrayBuffer>, width: number, height: number, depth: number): Uint8ClampedArray<ArrayBuffer> {
  if (depth === 4) return new Uint8ClampedArray(raw.buffer, raw.byteOffset, raw.byteLength);
  const out = new Uint8ClampedArray(width * height * 4);
  for (let i = 0, j = 0; i < raw.length; i += 3, j += 4) {
    out[j] = raw[i];
    out[j + 1] = raw[i + 1];
    out[j + 2] = raw[i + 2];
    out[j + 3] = 255;
  }
  return out;
}

export class KittyGraphics {
  readonly images = new Map<number, KittyImage>();
  readonly placements = new Map<number, KittyPlacement>();
  placed = 0;
  private state = S.Normal;
  private parts: Uint8Array[] = [];
  private size = 0;
  private pending: Pending | null = null;
  private tick = 0;
  private nextKey = 0;
  private nextImage = 0x7fff0000;
  private total = 0;
  private epoch = 0;
  private dropped = 0;
  private queue: Promise<void> = Promise.resolve();
  private queued = 0;
  private pen = new Pen();
  private drawn = 0;
  private since = 0;
  private held: Held[] | null = null;
  private heldBytes = 0;
  private heldTimer: ReturnType<typeof setTimeout> | undefined;
  private releasing = false;
  private out: (chunk: Uint8Array) => void = () => {};

  constructor(
    private host: KittyHost,
    private limits: KittyLimits = DESKTOP_LIMITS,
  ) {}

  hasPlacements(): boolean {
    for (const p of this.placements.values()) if (!p.hidden) return true;
    return false;
  }

  totalBytes(): number {
    return this.total;
  }

  touch(image: KittyImage): void {
    image.used = ++this.tick;
  }

  clear(): void {
    this.release();
    this.epoch++;
    this.state = S.Normal;
    this.abort();
    for (const img of this.images.values()) img.bitmap?.close();
    this.images.clear();
    for (const p of this.placements.values()) p.hidden = true;
    this.total = 0;
  }

  reset(): void {
    clearTimeout(this.heldTimer);
    this.held = null;
    this.epoch++;
    this.abort();
    this.state = S.Normal;
    for (const img of this.images.values()) img.bitmap?.close();
    this.images.clear();
    this.placements.clear();
    this.total = 0;
    this.nextKey = 0;
    this.drawn = 0;
    this.pen.reset();
  }

  private replaying(): boolean {
    return this.releasing || this.host.replaying();
  }

  feed(bytes: Uint8Array, out: (chunk: Uint8Array) => void): void {
    this.out = out;
    const live = !this.host.replaying();
    const more = this.host.more?.();
    if (live || (more === undefined && Date.now() - this.since > REPLAY_WINDOW)) {
      this.release();
      this.drawn = 0;
      this.since = Date.now();
    }
    this.scan(bytes);
    if (!this.held) return;
    if (more === false || this.heldBytes > HOLD_BYTES) return this.release();
    clearTimeout(this.heldTimer);
    if (more === undefined) this.heldTimer = setTimeout(() => this.release(), HOLD_QUIET);
  }

  private emit(bytes: Uint8Array): void {
    if (this.held) {
      this.heldBytes += bytes.length;
      this.held.push({ text: bytes.slice() });
      return;
    }
    this.pen.feed(bytes);
    this.out(bytes);
  }

  /** The end of a long replay waits here, so that the images which do not fit are the oldest ones and not those on the screen. */
  release(): void {
    const held = this.held;
    if (!held) return;
    clearTimeout(this.heldTimer);
    this.held = null;
    const sizes = new Map<number, { width: number; height: number }>();
    const costs = held.map((h) => {
      try {
        return 'keys' in h ? this.cost(h.keys, h.data, sizes) : 0;
      } catch {
        return 0;
      }
    });
    let room = this.limits.cells * REPLAY_CELLS - this.drawn;
    let first = held.length;
    while (first > 0 && costs[first - 1] <= room) room -= costs[--first];
    this.releasing = true;
    try {
      held.forEach((h, i) => {
        if ('text' in h) return this.emit(h.text);
        try {
          if (i >= first || !costs[i]) this.run(h.keys, h.data);
          else if (h.keys.a === 'T') this.run({ ...h.keys, a: 't' }, h.data);
        } catch (e) {
          console.warn('kitty graphics: command failed', e);
        }
      });
    } finally {
      this.releasing = false;
    }
  }

  private cost(keys: Keys, data: string, sizes: Map<number, { width: number; height: number }>): number {
    const id = num(keys.i);
    if (keys.a === 'p') {
      const image = sizes.get(id) ?? this.images.get(id);
      return image ? this.area(keys, image, 0) : 0;
    }
    if ((keys.a ?? 't') !== 't' && keys.a !== 'T') return 0;
    const image = this.check(keys, data);
    if (typeof image === 'string') return 0;
    if (id) sizes.set(id, image);
    return keys.a === 'T' ? this.area(keys, image, 0) : 0;
  }

  private scan(bytes: Uint8Array): void {
    if (this.state === S.Normal && !hasApc(bytes)) return this.emit(bytes);
    let run = 0;
    let i = 0;
    const n = bytes.length;
    const flush = (end: number) => {
      if (end <= run) return;
      this.emit(bytes.subarray(run, end));
    };
    while (i < n) {
      switch (this.state) {
        case S.Normal: {
          const e = bytes.indexOf(ESC, i);
          if (e < 0 || e === n - 1) {
            if (e < 0) return flush(n);
            flush(e);
            this.state = S.Esc;
            return;
          }
          if (bytes[e + 1] === UNDERSCORE) {
            flush(e);
            this.state = S.Intro;
            i = run = e + 2;
          } else i = e + 1;
          break;
        }
        case S.Esc:
          if (bytes[i] === UNDERSCORE) {
            this.state = S.Intro;
            i = run = i + 1;
          } else {
            this.emit(Uint8Array.of(ESC));
            this.state = S.Normal;
            run = i;
          }
          break;
        case S.Intro:
          if (bytes[i] === G) {
            this.state = S.Body;
            this.parts = [];
            this.size = 0;
            i = run = i + 1;
          } else {
            this.emit(Uint8Array.of(ESC, UNDERSCORE));
            this.state = S.Normal;
            run = i;
          }
          break;
        case S.Body:
        case S.Discard: {
          let e = i;
          while (e < n && bytes[e] !== ESC && bytes[e] !== CAN && bytes[e] !== SUB) e++;
          if (this.state === S.Body) this.take(bytes.subarray(run, e));
          else this.dropped += e - i;
          if (this.state === S.Discard && this.dropped > this.limits.payload * 2) {
            this.abort();
            this.state = S.Normal;
            i = run = e;
            break;
          }
          if (e >= n) return;
          if (bytes[e] === ESC) this.state = this.state === S.Body ? S.BodyEsc : S.DiscardEsc;
          else {
            this.abort();
            this.state = S.Normal;
          }
          i = run = e + 1;
          break;
        }
        case S.BodyEsc:
        case S.DiscardEsc: {
          const body = this.state === S.BodyEsc;
          if (bytes[i] === BACKSLASH) {
            this.state = S.Normal;
            if (body) this.finish();
            else this.abort();
            i = run = i + 1;
          } else {
            this.abort();
            this.state = S.Esc;
            run = i;
          }
          break;
        }
      }
    }
    if (this.state === S.Normal) flush(n);
  }

  private abort(): void {
    this.parts = [];
    this.size = 0;
    this.pending = null;
    this.dropped = 0;
  }

  private take(chunk: Uint8Array): void {
    if (!chunk.length) return;
    this.size += chunk.length;
    if (this.size > this.limits.payload) {
      this.abort();
      this.state = S.Discard;
      return;
    }
    this.parts.push(chunk.slice());
  }

  private finish(): void {
    const body = this.parts.length === 1 ? decoder.decode(this.parts[0]) : decoder.decode(concat(this.parts, this.size));
    this.parts = [];
    this.size = 0;
    try {
      this.command(body);
    } catch (e) {
      console.warn('kitty graphics: command failed', e);
    }
  }

  private command(body: string): void {
    const semi = body.indexOf(';');
    const keys = parseKeys(semi < 0 ? body : body.slice(0, semi));
    const data = semi < 0 ? '' : body.slice(semi + 1);
    if (keys.a === undefined && (data === 'OK' || /^E[A-Z]+:/.test(data))) return;
    const p = this.pending;
    if (p && (keys.a === undefined || keys.a === 't' || keys.a === 'T') && keys.f === undefined && keys.s === undefined && keys.v === undefined) {
      p.size += data.length;
      if (p.size > this.limits.payload) {
        this.pending = null;
        return this.fail(p.keys, 'ENOMEM', 'image too large');
      }
      p.parts.push(data);
      if (keys.m !== '1') {
        this.pending = null;
        this.run(p.keys, p.parts.join(''));
      }
      return;
    }
    this.pending = null;
    if (keys.m === '1') {
      this.pending = { keys, parts: [data], size: data.length };
      return;
    }
    this.run(keys, data);
  }

  private run(keys: Keys, data: string): void {
    if (!this.releasing && !this.held && this.host.replaying() && this.drawn > (this.limits.cells * REPLAY_CELLS) / 2) {
      this.held = [];
      this.heldBytes = 0;
    }
    if (this.held) {
      this.heldBytes += data.length;
      this.held.push({ keys, data });
      return;
    }
    const action = keys.a ?? 't';
    if (action === 'q') return this.query(keys, data);
    if (action === 't' || action === 'T') return this.transmit(keys, data, action === 'T');
    if (action === 'p') return this.put(keys);
    if (action === 'd') return this.remove(keys);
  }

  private reply(keys: Keys, id: number, message: string, ok: boolean, muted: boolean): string | null {
    const q = num(keys.q);
    if (muted || q === 2 || (ok && q === 1)) return null;
    const number = num(keys.I);
    if (!id && !number) return null;
    const ids = number ? `i=${id},I=${number}` : `i=${id}`;
    return `\x1b_G${ids};${message}\x1b\\`;
  }

  private answer(keys: Keys, id: number, message: string, ok: boolean, muted = this.replaying(), send = (d: string) => this.host.reply(d)): void {
    const data = this.reply(keys, id, message, ok, muted);
    if (data) send(data);
  }

  private fail(keys: Keys, code: string, message: string, id = num(keys.i), muted?: boolean, send?: (d: string) => void): void {
    this.answer(keys, id, `${code}:${message}`, false, muted, send);
  }

  private check(keys: Keys, data: string): { width: number; height: number; format: number; depth: number } | string {
    if ((keys.t ?? 'd') !== 'd') return 'EPERM:only direct transmission is supported';
    const format = num(keys.f, 32);
    if (format !== 24 && format !== 32 && format !== 100) return 'EINVAL:unsupported format';
    const compressed = keys.o;
    if (compressed !== undefined && (compressed !== 'z' || format === 100)) return 'EINVAL:unsupported compression';
    let width: number;
    let height: number;
    if (format === 100) {
      const size = pngSize(data);
      if (!size) return 'EBADPNG:not a PNG image';
      ({ width, height } = size);
    } else {
      width = num(keys.s);
      height = num(keys.v);
      if (!width || !height) return 'EINVAL:missing image size';
    }
    if (width < 1 || height < 1 || width > MAX_DIM || height > MAX_DIM) return 'EINVAL:bad image size';
    const bytes = width * height * 4;
    if (bytes > this.limits.image || bytes > this.limits.total) return 'ENOMEM:image too large';
    const depth = format === 24 ? 3 : 4;
    if (format !== 100 && !compressed && b64Length(data) !== width * height * depth) return 'EINVAL:data size does not match the image size';
    return { width, height, format, depth };
  }

  private query(keys: Keys, data: string): void {
    const id = num(keys.i);
    const r = this.check(keys, data);
    if (typeof r === 'string') {
      const [code, ...rest] = r.split(':');
      return this.fail(keys, code, rest.join(':'), id);
    }
    this.answer(keys, id, 'OK', true);
  }

  private transmit(keys: Keys, data: string, display: boolean): void {
    const r = this.check(keys, data);
    if (typeof r === 'string') {
      const [code, ...rest] = r.split(':');
      return this.fail(keys, code, rest.join(':'));
    }
    let id = num(keys.i);
    if (!id) id = this.nextImage++;
    const given = num(keys.i) || num(keys.I) ? id : 0;
    const old = this.images.get(id);
    if (old) this.discard(old);
    const image: KittyImage = { id, width: r.width, height: r.height, bytes: r.width * r.height * 4, bitmap: null, used: ++this.tick };
    this.images.set(id, image);
    this.total += image.bytes;
    this.evict(image);
    const epoch = this.epoch;
    const muted = this.replaying();
    let fits = true;
    const live = () => epoch === this.epoch && this.images.get(id) === image;
    if (this.queued + data.length > this.limits.waiting) {
      this.discard(image);
      return this.fail(keys, 'ENOMEM', 'too many images waiting to be decoded', given, muted);
    }
    this.queued += data.length;
    const settle = muted || this.reply(keys, given, 'E', false, false) === null ? undefined : this.host.slot?.();
    const send = settle ?? ((d: string) => this.host.reply(d));
    this.queue = this.queue.then(async () => {
      try {
        if (!live()) return;
        const bitmap = await this.decode(keys, data, r);
        if (!live()) return bitmap.close();
        image.bitmap = bitmap;
        this.host.changed();
        if (fits) this.answer(keys, given, 'OK', true, muted, send);
        else this.fail(keys, 'ENOMEM', TOO_MANY, given, muted, send);
      } catch {
        if (!live()) return;
        this.discard(image);
        this.fail(keys, 'EBADF', 'could not decode the image', given, muted, send);
      } finally {
        this.queued -= data.length;
        settle?.();
      }
    });
    fits = !display || this.place(keys, image);
  }

  private async decode(keys: Keys, data: string, r: { width: number; height: number; format: number; depth: number }): Promise<ImageBitmap> {
    let raw = fromBase64(data);
    if (r.format === 100) {
      const bitmap = await createImageBitmap(new Blob([raw], { type: 'image/png' }));
      if (bitmap.width !== r.width || bitmap.height !== r.height) {
        bitmap.close();
        throw new Error('size mismatch');
      }
      return bitmap;
    }
    const expected = r.width * r.height * r.depth;
    if (keys.o === 'z') raw = await inflate(raw, expected);
    if (raw.length !== expected) throw new Error('size mismatch');
    return createImageBitmap(new ImageData(toRgba(raw, r.width, r.height, r.depth), r.width, r.height));
  }

  private discard(image: KittyImage): void {
    image.bitmap?.close();
    image.bitmap = null;
    if (this.images.get(image.id) === image) {
      this.images.delete(image.id);
      this.total -= image.bytes;
    }
  }

  private evict(keep: KittyImage): void {
    while (this.total > this.limits.total || this.images.size > this.limits.images) {
      let oldest: KittyImage | null = null;
      for (const img of this.images.values()) if (img !== keep && (!oldest || img.used < oldest.used)) oldest = img;
      if (!oldest) return;
      this.discard(oldest);
    }
    this.host.changed();
  }

  private put(keys: Keys): void {
    const id = num(keys.i);
    const image = this.images.get(id);
    if (!image) return this.fail(keys, 'ENOENT', 'image not found');
    if (this.place(keys, image)) this.answer(keys, id, 'OK', true);
    else this.fail(keys, 'ENOMEM', TOO_MANY);
  }

  private remove(keys: Keys): void {
    const kind = keys.d ?? 'a';
    const free = kind === kind.toUpperCase() && kind !== kind.toLowerCase();
    const which = kind.toLowerCase();
    if (which === 'a') {
      for (const p of this.placements.values()) p.hidden = true;
      if (free) for (const img of [...this.images.values()]) this.discard(img);
    } else if (which === 'i') {
      const id = num(keys.i);
      for (const p of this.placements.values()) if (p.image === id) p.hidden = true;
      const img = this.images.get(id);
      if (img && free) this.discard(img);
    } else return;
    this.host.changed();
  }

  private fit(keys: Keys, image: { width: number; height: number }, x0: number): { cols: number; rows: number; fw: number; fh: number } | null {
    const cell = this.host.cell();
    const termCols = this.host.cols();
    if (!cell || !(cell.width > 0) || !(cell.height > 0) || termCols < 1) return null;
    if (keys.U === '1') return null;
    const avail = Math.max(1, termCols - x0);
    let dw = image.width;
    let dh = image.height;
    const c = num(keys.c);
    const r = num(keys.r);
    if (c && r) {
      dw = c * cell.width;
      dh = r * cell.height;
    } else if (c) {
      dw = c * cell.width;
      dh = (image.height * dw) / image.width;
    } else if (r) {
      dh = r * cell.height;
      dw = (image.width * dh) / image.height;
    }
    const fit = Math.min(1, (avail * cell.width) / dw, (MAX_ROWS * cell.height) / dh);
    dw *= fit;
    dh *= fit;
    const cols = Math.max(1, Math.min(avail, Math.ceil(dw / cell.width - 1e-6)));
    const rows = Math.max(1, Math.min(MAX_ROWS, Math.ceil(dh / cell.height - 1e-6)));
    return { cols, rows, fw: Math.min(1, dw / (cols * cell.width)), fh: Math.min(1, dh / (rows * cell.height)) };
  }

  private area(keys: Keys, image: { width: number; height: number }, x0: number): number {
    const f = this.fit(keys, image, x0);
    return f ? f.cols * f.rows : 0;
  }

  /** False when the images of this feed, or of this second of a replay, already cover too many cells. */
  private place(keys: Keys, image: KittyImage): boolean {
    const x0 = Math.min(Math.max(0, this.host.cursorX()), Math.max(0, this.host.cols() - 1));
    const fit = this.fit(keys, image, x0);
    if (!fit) return true;
    const { cols, rows, fw, fh } = fit;
    if (this.drawn + cols * rows > this.limits.cells * (this.replaying() ? REPLAY_CELLS : 1)) return false;
    this.drawn += cols * rows;
    const key = (this.nextKey % 0xffffff) + 1;
    this.nextKey = key;
    this.placed++;
    this.placements.delete(key);
    this.placements.set(key, { image: image.id, cols, rows, fw, fh, hidden: false });
    while (this.placements.size > this.limits.placements) this.placements.delete(this.placements.keys().next().value as number);
    this.host.write(encoder.encode(reserve(key, cols, rows, keys.C === '1', x0, this.pen.restore())));
    this.host.changed();
    return true;
  }
}

function hasApc(bytes: Uint8Array): boolean {
  let i = bytes.indexOf(ESC);
  while (i >= 0) {
    if (i === bytes.length - 1 || bytes[i + 1] === UNDERSCORE) return true;
    i = bytes.indexOf(ESC, i + 1);
  }
  return false;
}

function concat(parts: Uint8Array[], size: number): Uint8Array {
  const out = new Uint8Array(size);
  let n = 0;
  for (const p of parts) {
    out.set(p, n);
    n += p.length;
  }
  return out;
}
