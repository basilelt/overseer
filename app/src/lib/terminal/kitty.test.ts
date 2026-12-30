import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { b64Length, DESKTOP_LIMITS, KittyGraphics, MARKER, num, parseKeys, pngSize, reserve, type KittyHost, type KittyLimits } from './kitty';

const enc = new TextEncoder();
const dec = new TextDecoder();
const apc = (keys: string, data = '') => `\x1b_G${keys}${data ? `;${data}` : ''}\x1b\\`;
const rgba = (w: number, h: number) => btoa(String.fromCharCode(...new Uint8Array(w * h * 4).fill(1)));
const rgb = (w: number, h: number) => btoa(String.fromCharCode(...new Uint8Array(w * h * 3).fill(2)));

function pngHeader(w: number, h: number): string {
  const be = (n: number) => String.fromCharCode((n >>> 24) & 255, (n >>> 16) & 255, (n >>> 8) & 255, n & 255);
  return btoa(`\x89PNG\r\n\x1a\n${be(13)}IHDR${be(w)}${be(h)}\x08\x06\x00\x00\x00`);
}

interface Rig {
  g: KittyGraphics;
  plain: () => string;
  written: string[];
  replies: string[];
  changed: ReturnType<typeof vi.fn>;
  feed: (s: string | Uint8Array) => void;
}

let replaying = false;

function rig(limits: KittyLimits = DESKTOP_LIMITS, over: Partial<KittyHost> = {}): Rig {
  const written: string[] = [];
  const replies: string[] = [];
  const changed = vi.fn();
  const host: KittyHost = {
    cell: () => ({ width: 8, height: 16 }),
    cols: () => 80,
    cursorX: () => 0,
    write: (b) => written.push(dec.decode(b)),
    reply: (s) => replies.push(s),
    replaying: () => replaying,
    changed,
    ...over,
  };
  const g = new KittyGraphics(host, limits);
  const out: string[] = [];
  return {
    g,
    plain: () => out.join(''),
    written,
    replies,
    changed,
    feed: (s) => g.feed(typeof s === 'string' ? enc.encode(s) : s, (c) => out.push(dec.decode(c, { stream: true }))),
  };
}

const closed: ImageBitmap[] = [];

beforeEach(() => {
  closed.length = 0;
  replaying = false;
  vi.stubGlobal('createImageBitmap', async (src: unknown) => {
    const bm = { width: (src as { width?: number }).width ?? 0, height: (src as { height?: number }).height ?? 0, close: () => closed.push(bm as unknown as ImageBitmap) };
    if (src instanceof Blob) {
      const head = new Uint8Array(await src.arrayBuffer());
      const at = (i: number) => ((head[i] << 24) | (head[i + 1] << 16) | (head[i + 2] << 8) | head[i + 3]) >>> 0;
      bm.width = at(16);
      bm.height = at(20);
    }
    return bm as unknown as ImageBitmap;
  });
  vi.stubGlobal(
    'ImageData',
    class {
      constructor(
        public data: Uint8ClampedArray,
        public width: number,
        public height: number,
      ) {}
    },
  );
});

afterEach(() => vi.unstubAllGlobals());

const settle = () => new Promise((r) => setTimeout(r, 0));

describe('helpers', () => {
  it('parses control data', () => {
    expect(parseKeys('a=T,f=100,i=7')).toEqual({ a: 'T', f: '100', i: '7' });
    expect(parseKeys('')).toEqual({});
    expect(parseKeys('junk,=x,k=')).toEqual({ k: '' });
  });

  it('reads numbers strictly', () => {
    expect(num('12')).toBe(12);
    expect(num('-1', 5)).toBe(5);
    expect(num('1.5', 5)).toBe(5);
    expect(num('x', 5)).toBe(5);
    expect(num(undefined, 3)).toBe(3);
    expect(num('99999999999', 4)).toBe(4);
  });

  it('reads the size of a PNG from its header', () => {
    expect(pngSize(pngHeader(300, 200))).toEqual({ width: 300, height: 200 });
    expect(pngSize(btoa('x'.repeat(40)))).toBeNull();
    expect(pngSize('short')).toBeNull();
    expect(pngSize('!!!'.repeat(20))).toBeNull();
  });

  it('computes the decoded length of base64', () => {
    for (const n of [0, 1, 2, 3, 10, 11]) expect(b64Length(btoa('a'.repeat(n)))).toBe(n);
  });

  it('builds the reserved cells', () => {
    const s = reserve(0x010203, 2, 2, false, 4);
    expect(s.split(String.fromCodePoint(MARKER))).toHaveLength(5);
    expect(s).toContain('38;2;1;2;3');
    expect(s.match(/\x1b\[5G/g)).toHaveLength(2);
    expect(s).toContain('\n');
    expect(s.endsWith('\x1b[39;49m')).toBe(true);
    expect(s).not.toContain('\x1b7');
    expect(reserve(1, 2, 2, true, 0).endsWith('\x1b[1G\x1b[1A')).toBe(true);
    expect(reserve(1, 2, 1, true, 0).endsWith('\x1b[1G')).toBe(true);
  });
});

describe('stream filter', () => {
  it('returns the very same bytes when there is no escape sequence', () => {
    const r = rig();
    const bytes = enc.encode('plain output\r\n');
    const seen: Uint8Array[] = [];
    r.g.feed(bytes, (c) => seen.push(c));
    expect(seen).toEqual([bytes]);
  });

  it('passes ordinary escape sequences through untouched', () => {
    const r = rig();
    const s = '\x1b[31mred\x1b[0m\x1b]0;title\x07\x1b7\x1b8';
    r.feed(s);
    expect(r.plain()).toBe(s);
  });

  it('strips a graphics sequence and keeps the text around it', () => {
    const r = rig();
    r.feed(`before${apc('a=t,f=32,s=1,v=1,i=1', rgba(1, 1))}after`);
    expect(r.plain()).toBe('beforeafter');
    expect(r.g.images.has(1)).toBe(true);
  });

  it('gives the same result however the stream is cut', () => {
    const whole = `x\x1b[1m${apc('a=T,f=32,s=2,v=2,i=3', rgba(2, 2))}y\x1b_Hother\x1b\\z\x1b`;
    const ref = rig();
    ref.feed(whole);
    const bytes = enc.encode(whole);
    for (let cut = 1; cut < bytes.length; cut++) {
      const r = rig();
      r.feed(bytes.subarray(0, cut));
      r.feed(bytes.subarray(cut));
      expect(r.plain() + r.written.join('')).toBe(ref.plain() + ref.written.join(''));
      expect(r.g.placements.size).toBe(1);
    }
  });

  it('feeds one byte at a time', () => {
    const r = rig();
    for (const b of enc.encode(`a${apc('a=t,f=32,s=1,v=1,i=2', rgba(1, 1))}b`)) r.feed(Uint8Array.of(b));
    expect(r.plain()).toBe('ab');
    expect(r.g.images.has(2)).toBe(true);
  });

  it('forwards an unrelated APC sequence', () => {
    const r = rig();
    r.feed('a\x1b_Xhello\x1b\\b');
    expect(r.plain()).toBe('a\x1b_Xhello\x1b\\b');
  });

  it('forwards a lone escape that ends a chunk once the next byte shows it is not APC', () => {
    const r = rig();
    r.feed('a\x1b');
    expect(r.plain()).toBe('a');
    r.feed('[0m');
    expect(r.plain()).toBe('a\x1b[0m');
  });

  it('aborts the sequence at an escape that does not end it and hands the escape to the terminal', () => {
    const r = rig();
    r.feed('\x1b_Ga=t,i=9;ab\x1b[31mred');
    expect(r.plain()).toBe('\x1b[31mred');
    expect(r.g.images.size).toBe(0);
  });

  it('aborts at CAN and SUB', () => {
    for (const c of ['\x18', '\x1a']) {
      const r = rig();
      r.feed(`\x1b_Ga=t,i=9;ab${c}after`);
      expect(r.plain()).toBe('after');
    }
  });

  it('starts a new sequence right after an aborted one', () => {
    const r = rig();
    r.feed(`\x1b_Ga=t;ab${apc('a=t,f=32,s=1,v=1,i=3', rgba(1, 1))}x`);
    expect(r.g.images.has(3)).toBe(true);
    expect(r.plain()).toBe('x');
  });

  it('never swallows output after an unterminated sequence', () => {
    const r = rig();
    r.feed('before\x1b_G');
    for (let i = 0; i < 50; i++) r.feed(`prompt ${i}\x1b[0m\r\n`);
    expect(r.plain()).toContain('prompt 49');
  });

  it('gives up on a sequence that never ends once it is far past the cap', () => {
    const r = rig({ ...DESKTOP_LIMITS, payload: 100 });
    r.feed(`\x1b_G${'A'.repeat(150)}`);
    for (let i = 0; i < 4; i++) r.feed('A'.repeat(100));
    r.feed('visible');
    expect(r.plain()).toContain('visible');
  });

  it('ignores replies echoed back as output', () => {
    const r = rig();
    r.feed('\x1b_Gi=1;OK\x1b\\\x1b_Gi=1;ENOENT:image not found\x1b\\');
    expect(r.replies).toEqual([]);
    expect(r.plain()).toBe('');
  });

  it('drops an oversized sequence up to its terminator and goes on', () => {
    const r = rig({ ...DESKTOP_LIMITS, payload: 400 });
    r.feed(`a\x1b_Ga=t,f=32,s=1,v=1,i=1;${'A'.repeat(500)}`);
    r.feed(`${'A'.repeat(500)}\x1b\\b`);
    expect(r.plain()).toBe('ab');
    expect(r.g.images.size).toBe(0);
  });

  it('survives garbage inside the sequence', () => {
    const r = rig();
    r.feed('\x1b_G;;;,,,===\x00\xff\x1b\\ok');
    r.feed('\x1b_Ga=t,f=32,s=1,v=1,i=4;!!!!\x1b\\');
    expect(r.plain()).toContain('ok');
    expect(r.g.images.size).toBe(0);
  });

  it('forgets a partial sequence on reset', () => {
    const r = rig();
    r.feed('\x1b_Ga=t,f=32,s=1,v=1,i=1;AAAA');
    r.g.reset();
    r.feed('plain');
    expect(r.plain()).toBe('plain');
  });
});

describe('transmission', () => {
  it('stores a raw RGBA image and answers OK once it is decoded', async () => {
    const r = rig();
    r.feed(apc('a=t,f=32,s=2,v=2,i=1', rgba(2, 2)));
    expect(r.replies).toEqual([]);
    await settle();
    expect(r.replies).toEqual(['\x1b_Gi=1;OK\x1b\\']);
    const img = r.g.images.get(1)!;
    expect(img.bitmap).not.toBeNull();
    expect(r.g.totalBytes()).toBe(16);
    expect(r.changed).toHaveBeenCalled();
  });

  it('stores an RGB image', async () => {
    const r = rig();
    r.feed(apc('a=t,f=24,s=2,v=2,i=1', rgb(2, 2)));
    await settle();
    expect(r.g.images.get(1)?.bitmap).not.toBeNull();
  });

  it('stores a PNG using the size in its header', async () => {
    const r = rig();
    r.feed(apc('a=t,f=100,i=1', pngHeader(40, 30)));
    await settle();
    const img = r.g.images.get(1)!;
    expect([img.width, img.height]).toEqual([40, 30]);
    expect(img.bitmap).not.toBeNull();
  });

  it('assembles chunks', async () => {
    const r = rig();
    const data = rgba(2, 2);
    r.feed(apc('a=t,f=32,s=2,v=2,i=1,m=1', data.slice(0, 8)));
    r.feed(apc('m=1', data.slice(8, 16)));
    r.feed(apc('m=0', data.slice(16)));
    await settle();
    expect(r.g.images.get(1)?.bitmap).not.toBeNull();
    expect(r.replies).toEqual(['\x1b_Gi=1;OK\x1b\\']);
  });

  it('continues a chunked transmission whose later chunks repeat the action, as kitten icat sends them', async () => {
    const r = rig();
    const data = rgba(2, 2);
    r.feed(apc('a=T,q=2,f=32,m=1,s=2,v=2,X=2', data.slice(0, 8)));
    r.feed(apc('a=T,q=2,m=1', data.slice(8, 16)));
    r.feed(apc('a=T,q=2', data.slice(16)));
    await settle();
    const [img] = [...r.g.images.values()];
    expect([img.width, img.height]).toEqual([2, 2]);
    expect(img.bitmap).not.toBeNull();
    expect(r.g.placements.size).toBe(1);
  });

  it('starts over when a new command interrupts a chunked one', async () => {
    const r = rig();
    r.feed(apc('a=t,f=32,s=2,v=2,i=1,m=1', rgba(2, 2).slice(0, 8)));
    r.feed(apc('a=t,f=32,s=1,v=1,i=2', rgba(1, 1)));
    await settle();
    expect([...r.g.images.keys()]).toEqual([2]);
  });

  it('refuses file, temporary file and shared memory transmission', () => {
    for (const t of ['f', 't', 's']) {
      const r = rig();
      r.feed(apc(`a=T,f=100,t=${t},i=1`, btoa('/etc/passwd')));
      expect(r.replies[0]).toBe('\x1b_Gi=1;EPERM:only direct transmission is supported\x1b\\');
      expect(r.g.images.size).toBe(0);
      expect(r.written).toEqual([]);
    }
  });

  it('rejects unknown formats, bad sizes and mismatched data', () => {
    const cases: [string, string, string][] = [
      ['a=t,f=7,s=1,v=1,i=1', rgba(1, 1), 'EINVAL:unsupported format'],
      ['a=t,f=32,i=1', rgba(1, 1), 'EINVAL:missing image size'],
      ['a=t,f=32,s=99999,v=1,i=1', rgba(1, 1), 'EINVAL:bad image size'],
      ['a=t,f=32,s=2,v=2,i=1', rgba(1, 1), 'EINVAL:data size does not match the image size'],
      ['a=t,f=100,i=1', btoa('not a png at all, certainly not'.repeat(2)), 'EBADPNG:not a PNG image'],
      ['a=t,f=32,s=1,v=1,i=1,o=x', rgba(1, 1), 'EINVAL:unsupported compression'],
      ['a=t,f=100,i=1,o=z', pngHeader(1, 1), 'EINVAL:unsupported compression'],
    ];
    for (const [keys, data, message] of cases) {
      const r = rig();
      r.feed(apc(keys, data));
      expect(r.replies).toEqual([`\x1b_Gi=1;${message}\x1b\\`]);
    }
  });

  it('rejects an image above the per-image cap', () => {
    const r = rig({ ...DESKTOP_LIMITS, image: 1000 });
    r.feed(apc('a=t,f=32,s=100,v=100,i=1', rgba(1, 1)));
    expect(r.replies[0]).toContain('ENOMEM');
    expect(r.g.images.size).toBe(0);
  });

  it('answers a failed decode and drops the image', async () => {
    vi.stubGlobal('createImageBitmap', () => Promise.reject(new Error('bad')));
    const r = rig();
    r.feed(apc('a=t,f=32,s=1,v=1,i=1', rgba(1, 1)));
    await settle();
    expect(r.replies).toEqual(['\x1b_Gi=1;EBADF:could not decode the image\x1b\\']);
    expect(r.g.images.size).toBe(0);
    expect(r.g.totalBytes()).toBe(0);
  });

  it('honours the quiet flags', async () => {
    const quiet = rig();
    quiet.feed(apc('a=t,f=32,s=1,v=1,i=1,q=1', rgba(1, 1)));
    quiet.feed(apc('a=t,f=7,i=2,q=1', rgba(1, 1)));
    await settle();
    expect(quiet.replies).toHaveLength(1);
    const silent = rig();
    silent.feed(apc('a=t,f=7,i=2,q=2', rgba(1, 1)));
    expect(silent.replies).toEqual([]);
  });

  it('stays silent about images replayed from history, even when the decode ends after the replay', async () => {
    const r = rig();
    replaying = true;
    r.feed(apc('a=T,f=32,s=1,v=1,i=1', rgba(1, 1)));
    r.feed(apc('a=t,f=7,i=2', rgba(1, 1)));
    replaying = false;
    await settle();
    expect(r.replies).toEqual([]);
    expect(r.g.images.get(1)?.bitmap).not.toBeNull();
  });

  describe('a replay with more images than fit', () => {
    const limits = { ...DESKTOP_LIMITS, cells: 100 };
    const put = (n: number) => `${n};` + apc(`a=p,i=1,c=10,r=10,q=2`);
    const puts = (n: number) => Array.from({ length: n }, (_, i) => put(i)).join('');
    const keptAfter = (r: { log: string[] }) => [...r.log.join('').matchAll(/(\d+);(?=<image>)/g)].map((m) => Number(m[1]));
    const rigged = () => {
      const log: string[] = [];
      const r = rig(limits, { write: () => log.push('<image>') });
      const g = r.g;
      return { ...r, log, feed: (s: string) => g.feed(enc.encode(s), (c) => log.push(dec.decode(c))) };
    };
    const image = apc('a=t,f=32,s=1,v=1,i=1,q=2', rgba(1, 1));

    beforeEach(() => {
      replaying = true;
      vi.useFakeTimers();
    });
    afterEach(() => vi.useRealTimers());

    it('keeps the newest and drops the oldest of those that wait', () => {
      const r = rigged();
      r.feed(image + puts(20));
      vi.advanceTimersByTime(60);
      expect(keptAfter(r)).toEqual([0, 1, 2, 3, 4, 17, 18, 19]);
      expect(r.log.join('').replaceAll('<image>', '')).toBe(Array.from({ length: 20 }, (_, i) => `${i};`).join(''));
    });

    it('keeps the newest across frames, and writes what waits when the replay pauses', () => {
      const r = rigged();
      const filler = 'x'.repeat(64 * 1024);
      r.feed(image + puts(12) + filler);
      r.feed(puts(12).replace(/(\d+);/g, (_, n) => `${Number(n) + 12};`) + filler);
      expect(keptAfter(r)).toEqual([0, 1, 2, 3, 4]);
      vi.advanceTimersByTime(60);
      expect(keptAfter(r)).toEqual([0, 1, 2, 3, 4, 21, 22, 23]);
      expect(r.log.join('').endsWith('x')).toBe(true);
    });

    it.each([
      [6000, 0],
      [6000, 100],
      [64 * 1024, 100],
      [700, 400],
    ])('keeps the newest when the daemon gives the size, in frames of %i bytes %i ms apart', (size, wait) => {
      const all = enc.encode(image + puts(24).replaceAll(';', `;${'x'.repeat(1000)}`));
      const log: string[] = [];
      let left = all.length;
      const r = rig(limits, { write: () => log.push('<image>'), more: () => left > 0 });
      for (let i = 0; i < all.length; i += size) {
        left -= all.subarray(i, i + size).length;
        r.g.feed(all.subarray(i, i + size), (c) => log.push(dec.decode(c)));
        vi.advanceTimersByTime(wait);
      }
      const text = log.join('');
      expect([...text.matchAll(/(\d+);x+(?=<image>)/g)].map((m) => Number(m[1])).slice(-3)).toEqual([21, 22, 23]);
      expect(log.filter((l) => l === '<image>')).toHaveLength(8);
      expect(text.replaceAll('<image>', '')).toBe(dec.decode(all).replace(/\x1b_G[^\x1b]*\x1b\\/g, ''));
      r.g.feed(enc.encode('live'), (c) => log.push(dec.decode(c)));
      expect(log.at(-1)).toBe('live');
    });

    it('writes the text after an image that cannot be drawn', () => {
      vi.spyOn(console, 'warn').mockImplementation(() => {});
      const log: string[] = [];
      let bad = false;
      const r = rig(limits, { cols: () => { if (bad) throw new Error('gone'); return 80; } });
      r.g.feed(enc.encode(image + puts(8) + 'end'), (c) => log.push(dec.decode(c)));
      bad = true;
      r.g.release();
      expect(log.join('')).toContain('7;end');
      vi.mocked(console.warn).mockRestore();
    });

    it('writes what waits before live output and answers nothing about it', async () => {
      const r = rigged();
      r.feed(image + puts(5) + apc('a=T,f=32,s=1,v=1,i=9,c=10,r=10', rgba(1, 1)) + 'x'.repeat(64 * 1024));
      replaying = false;
      r.feed('live');
      expect(r.log.join('')).toMatch(/x<?.*live$/);
      expect(r.log.filter((l) => l === '<image>')).toHaveLength(6);
      vi.useRealTimers();
      await vi.waitFor(() => expect(r.g.images.get(9)?.bitmap).not.toBeNull());
      expect(r.replies).toEqual([]);
    });

    it('keeps the data of a dropped image for a later placement', () => {
      const r = rigged();
      r.feed(image + puts(5) + apc('a=T,f=32,s=1,v=1,i=9,c=10,r=10,q=2', rgba(1, 1)) + puts(3) + apc('a=p,i=9,c=10,r=5,q=2'));
      vi.advanceTimersByTime(60);
      expect(r.g.images.has(9)).toBe(true);
      expect([...r.g.placements.values()].filter((p) => p.image === 9)).toMatchObject([{ rows: 5 }]);
    });

    it('loses no text when images are switched off, and drops the wait on a new attach', () => {
      const r = rigged();
      r.feed(image + puts(6) + 'end' + 'x'.repeat(64 * 1024));
      r.g.clear();
      expect(r.log.join('')).toContain('end');
      const again = rigged();
      again.feed(image + puts(6) + 'end' + 'x'.repeat(64 * 1024));
      const before = again.log.length;
      again.g.reset();
      vi.advanceTimersByTime(1000);
      expect(again.log.length).toBe(before);
    });
  });

  it('decodes one image at a time and skips images that were replaced while waiting', async () => {
    let live = 0;
    let peak = 0;
    let decodes = 0;
    vi.stubGlobal('createImageBitmap', async () => {
      decodes++;
      peak = Math.max(peak, ++live);
      await Promise.resolve();
      live--;
      return { width: 1, height: 1, close() {} };
    });
    const r = rig();
    for (let i = 0; i < 10; i++) r.feed(apc('a=t,f=32,s=1,v=1,i=1', rgba(1, 1)));
    await vi.waitFor(() => expect(r.g.images.get(1)?.bitmap).not.toBeNull());
    expect(peak).toBe(1);
    expect(decodes).toBe(1);
  });

  it('accepts two images back to back that are each near the payload cap', async () => {
    const r = rig({ ...DESKTOP_LIMITS, payload: 150, waiting: 400 });
    r.feed(apc('a=t,f=32,s=5,v=4,i=1', rgba(5, 4)));
    r.feed(apc('a=t,f=32,s=5,v=4,i=2', rgba(5, 4)));
    r.feed(apc('a=t,f=32,s=5,v=4,i=3', rgba(5, 4)));
    expect(r.replies.some((x) => x.includes('ENOMEM'))).toBe(false);
    await settle();
    expect([...r.g.images.keys()]).toEqual([1, 2, 3]);
  });

  it('keeps the waiting data bounded in total', async () => {
    const r = rig({ ...DESKTOP_LIMITS, payload: 150, waiting: 250 });
    for (let i = 1; i <= 4; i++) r.feed(apc(`a=t,f=32,s=5,v=4,i=${i}`, rgba(5, 4)));
    expect(r.replies.filter((x) => x.includes('ENOMEM')).length).toBe(2);
    await settle();
    expect([...r.g.images.keys()]).toEqual([1, 2]);
  });

  it('refuses more queued data than the waiting cap', async () => {
    const r = rig({ ...DESKTOP_LIMITS, payload: 200, waiting: 200 });
    r.feed(apc('a=t,f=32,s=5,v=4,i=1', rgba(5, 4)));
    r.feed(apc('a=t,f=32,s=5,v=4,i=2', rgba(5, 4)));
    expect(r.replies.some((x) => x.includes('ENOMEM'))).toBe(true);
    await settle();
    expect(r.g.images.has(1)).toBe(true);
    expect(r.g.images.has(2)).toBe(false);
  });

  it('keeps placement keys when cleared, hiding what was drawn', async () => {
    const r = rig();
    r.feed(apc('a=T,f=32,s=8,v=16,i=1,q=2', rgba(8, 16)));
    r.g.clear();
    expect([...r.g.placements.values()].every((p) => p.hidden)).toBe(true);
    expect(r.g.images.size).toBe(0);
    r.feed(apc('a=T,f=32,s=8,v=16,i=2,q=2', rgba(8, 16)));
    expect([...r.g.placements.keys()]).toEqual([1, 2]);
  });

  it('drops a parser state left over when it is cleared', () => {
    const r = rig();
    r.feed('\x1b_Ga=t;ab');
    r.g.clear();
    r.feed('plain');
    expect(r.plain()).toBe('plain');
  });

  it('places an image at the cursor column and ignores unicode placeholder placements', () => {
    const r = rig(DESKTOP_LIMITS, { cursorX: () => 5 });
    r.feed(apc('a=T,f=32,s=8,v=16,i=1,q=2', rgba(8, 16)));
    expect(r.written[0]).toContain('\x1b[6G');
    r.feed(apc('a=T,f=32,s=8,v=16,i=2,U=1,q=2', rgba(8, 16)));
    expect(r.written).toHaveLength(1);
  });

  it('stays silent without an image id and numbers images on request', async () => {
    const r = rig();
    r.feed(apc('a=t,f=32,s=1,v=1', rgba(1, 1)));
    r.feed(apc('a=t,f=32,s=1,v=1,I=13', rgba(1, 1)));
    await settle();
    expect(r.replies).toHaveLength(1);
    expect(r.replies[0]).toMatch(/^\x1b_Gi=\d+,I=13;OK\x1b\\$/);
    expect(r.g.images.size).toBe(2);
  });

  it('answers a support query without storing anything', () => {
    const r = rig();
    r.feed(apc('i=31,s=1,v=1,a=q,t=d,f=24', rgb(1, 1)));
    expect(r.replies).toEqual(['\x1b_Gi=31;OK\x1b\\']);
    expect(r.g.images.size).toBe(0);
    const f = rig();
    f.feed(apc('i=31,s=1,v=1,a=q,t=f,f=24', rgb(1, 1)));
    expect(f.replies[0]).toContain('EPERM');
  });

  it('reserves the reply slot of a transmission so a later reply cannot overtake it', async () => {
    const order: string[] = [];
    const r = rig(DESKTOP_LIMITS, { slot: () => (d) => void (d && order.push(d)) });
    r.feed(apc('a=t,f=32,s=1,v=1,i=7', rgba(1, 1)));
    expect(order).toEqual([]);
    await vi.waitFor(() => expect(order).toEqual(['\x1b_Gi=7;OK\x1b\\']));
  });

  it('settles the reserved slot empty when the image is replaced before it decodes', async () => {
    const got: (string | undefined)[] = [];
    const r = rig(DESKTOP_LIMITS, { slot: () => (d) => void got.push(d) });
    r.feed(apc('a=t,f=32,s=1,v=1,i=7', rgba(1, 1)));
    r.g.reset();
    await vi.waitFor(() => expect(got).toEqual([undefined]));
  });

  it('keeps the number of stored images under the cap, dropping the oldest', async () => {
    const r = rig({ ...DESKTOP_LIMITS, images: 3 });
    for (let i = 1; i <= 5; i++) r.feed(apc(`a=t,f=24,s=1,v=1,q=2,i=${i}`, rgb(1, 1)));
    expect([...r.g.images.keys()]).toEqual([3, 4, 5]);
    await settle();
  });

  it('opens no reply slot for a transmission that can never be answered', () => {
    const slot = vi.fn(() => () => {});
    const r = rig(DESKTOP_LIMITS, { slot });
    r.feed(apc('a=t,f=24,s=1,v=1,q=2,i=1', rgb(1, 1)));
    r.feed(apc('a=t,f=24,s=1,v=1', rgb(1, 1)));
    expect(slot).not.toHaveBeenCalled();
    r.feed(apc('a=t,f=24,s=1,v=1,i=2', rgb(1, 1)));
    expect(slot).toHaveBeenCalledTimes(1);
  });

  it('inflates compressed data and rejects a bomb', async () => {
    const raw = new Uint8Array(4 * 4 * 4).fill(9);
    const z = new Blob([raw]).stream().pipeThrough(new CompressionStream('deflate'));
    const packed = new Uint8Array(await new Response(z).arrayBuffer());
    const r = rig();
    r.feed(apc('a=t,f=32,s=4,v=4,i=1,o=z', btoa(String.fromCharCode(...packed))));
    await settle();
    await vi.waitFor(() => expect(r.g.images.get(1)?.bitmap).not.toBeNull());

    const big = new Uint8Array(4 * 4 * 4 * 50).fill(9);
    const zb = new Blob([big]).stream().pipeThrough(new CompressionStream('deflate'));
    const bomb = new Uint8Array(await new Response(zb).arrayBuffer());
    const b = rig();
    b.feed(apc('a=t,f=32,s=4,v=4,i=1,o=z', btoa(String.fromCharCode(...bomb))));
    await vi.waitFor(() => expect(b.replies[0]).toContain('EBADF'));
    expect(b.g.images.size).toBe(0);
  });

  it('replaces an image sent again under the same id', async () => {
    const r = rig();
    r.feed(apc('a=t,f=32,s=1,v=1,i=1', rgba(1, 1)));
    await settle();
    r.feed(apc('a=t,f=32,s=2,v=1,i=1', rgba(2, 1)));
    await settle();
    expect(closed).toHaveLength(1);
    expect(r.g.totalBytes()).toBe(8);
  });

  it('evicts the least recently used image when over the total cap', async () => {
    const r = rig({ ...DESKTOP_LIMITS, total: 40 });
    for (const id of [1, 2]) r.feed(apc(`a=t,f=32,s=2,v=2,i=${id}`, rgba(2, 2)));
    await settle();
    r.g.touch(r.g.images.get(1)!);
    r.feed(apc('a=t,f=32,s=2,v=2,i=3', rgba(2, 2)));
    await settle();
    expect([...r.g.images.keys()].sort()).toEqual([1, 3]);
    expect(r.g.totalBytes()).toBe(32);
  });

  it('ignores a decode that finishes after a reset', async () => {
    const r = rig();
    r.feed(apc('a=t,f=32,s=1,v=1,i=1', rgba(1, 1)));
    r.g.reset();
    await settle();
    expect(r.g.images.size).toBe(0);
    expect(r.replies).toEqual([]);
  });

  it('does not throw on a command it does not know', () => {
    const r = rig();
    expect(() => r.feed(apc('a=z,i=1'))).not.toThrow();
    expect(() => r.feed(apc('a=d,d=x'))).not.toThrow();
  });
});

describe('placement', () => {
  const ready = async (r: Rig, w = 16, h = 32) => {
    r.feed(apc(`a=t,f=32,s=${w},v=${h},i=1`, rgba(w, h)));
    await settle();
  };

  it('reserves the cells an image covers and moves the cursor past it', async () => {
    const r = rig();
    r.feed(apc('a=T,f=32,s=16,v=32,i=1', rgba(16, 32)));
    expect(r.written).toHaveLength(1);
    expect(r.written[0]).toBe(reserve(1, 2, 2, false, 0));
    const pl = [...r.g.placements.values()][0];
    expect(pl).toMatchObject({ image: 1, cols: 2, rows: 2, fw: 1, fh: 1, hidden: false });
  });

  it('keeps the aspect ratio inside the cells for an image that is not a whole number of cells', () => {
    const r = rig();
    r.feed(apc('a=T,f=32,s=12,v=20,i=1', rgba(12, 20)));
    const pl = [...r.g.placements.values()][0];
    expect([pl.cols, pl.rows]).toEqual([2, 2]);
    expect(pl.fw).toBeCloseTo(12 / 16);
    expect(pl.fh).toBeCloseTo(20 / 32);
  });

  it('scales an image down to the room left on the line', () => {
    const r = rig(DESKTOP_LIMITS, { cursorX: () => 70 });
    r.feed(apc('a=T,f=32,s=160,v=32,i=1', rgba(160, 32)));
    const pl = [...r.g.placements.values()][0];
    expect(pl.cols).toBe(10);
    expect(pl.rows).toBe(1);
  });

  it('honours the columns and rows keys', () => {
    const r = rig();
    r.feed(apc('a=T,f=32,s=16,v=16,i=1,c=4,r=3', rgba(16, 16)));
    expect([...r.g.placements.values()][0]).toMatchObject({ cols: 4, rows: 3, fw: 1, fh: 1 });
    r.feed(apc('a=T,f=32,s=16,v=16,i=2,c=4', rgba(16, 16)));
    const pl = [...r.g.placements.values()][1];
    expect([pl.cols, pl.rows]).toEqual([4, 2]);
  });

  it('never reserves more than 255 rows', () => {
    const r = rig();
    r.feed(apc('a=T,f=32,s=1,v=1,i=2,r=1000', rgba(1, 1)));
    expect([...r.g.placements.values()][0].rows).toBeLessThanOrEqual(255);
  });

  it('places an existing image again', async () => {
    const r = rig();
    await ready(r);
    r.replies.length = 0;
    r.feed(apc('a=p,i=1,C=1'));
    r.feed(apc('a=p,i=1'));
    expect(r.g.placements.size).toBe(2);
    expect(r.written[0].endsWith('\x1b[1A')).toBe(true);
    expect(r.replies).toEqual(['\x1b_Gi=1;OK\x1b\\', '\x1b_Gi=1;OK\x1b\\']);
  });

  it('answers ENOENT when placing an image that is not there', () => {
    const r = rig();
    r.feed(apc('a=p,i=44'));
    expect(r.replies).toEqual(['\x1b_Gi=44;ENOENT:image not found\x1b\\']);
    expect(r.g.placements.size).toBe(0);
  });

  it('writes nothing when the cell size is unknown', () => {
    const r = rig(DESKTOP_LIMITS, { cell: () => null });
    r.feed(apc('a=T,f=32,s=1,v=1,i=1', rgba(1, 1)));
    expect(r.written).toEqual([]);
    expect(r.g.placements.size).toBe(0);
  });

  it('caps the number of placements, dropping the oldest', async () => {
    const r = rig({ ...DESKTOP_LIMITS, placements: 3 });
    await ready(r, 1, 1);
    for (let i = 0; i < 5; i++) r.feed(apc('a=p,i=1,q=2'));
    expect(r.g.placements.size).toBe(3);
    expect([...r.g.placements.keys()]).toEqual([3, 4, 5]);
  });

  it('hides placements on delete and frees images on an uppercase delete', async () => {
    const r = rig();
    await ready(r, 8, 16);
    r.feed(apc('a=p,i=1,q=2'));
    r.feed(apc('a=d,d=i,i=1'));
    expect([...r.g.placements.values()].every((p) => p.hidden)).toBe(true);
    expect(r.g.images.has(1)).toBe(true);
    r.feed(apc('a=d,d=I,i=1'));
    expect(r.g.images.size).toBe(0);
    await ready(r, 8, 16);
    r.feed(apc('a=d'));
    expect(r.g.images.has(1)).toBe(true);
    r.feed(apc('a=d,d=A'));
    expect(r.g.images.size).toBe(0);
  });

  it('keeps the pen when an escape ends one chunk and its sequence starts the next', async () => {
    const r = rig();
    await ready(r);
    r.feed('\x1b');
    r.feed('[31m');
    r.feed(apc('a=T,f=32,s=8,v=16,i=1,q=2', rgba(8, 16)));
    expect(r.written.join('')).toContain('\x1b[39;49;31m');
  });

  it('forgets everything on reset', async () => {
    const r = rig();
    await ready(r);
    r.feed(apc('a=p,i=1,q=2'));
    r.g.reset();
    expect(r.g.hasPlacements()).toBe(false);
    expect(r.g.images.size).toBe(0);
    expect(r.g.totalBytes()).toBe(0);
  });
});
