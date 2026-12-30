import { beforeAll, describe, expect, it, vi } from 'vitest';
import { Ghostty } from 'ghostty-web';
import { KittyGraphics, MARKER, markerKey, reserve, type KittyHost } from './kitty';

let wasm: WebAssembly.Module;

beforeAll(async () => {
  const fsModule = 'node:fs/promises';
  const { readFile } = (await import(/* @vite-ignore */ fsModule)) as { readFile(path: URL): Promise<Uint8Array<ArrayBuffer>> };
  wasm = await WebAssembly.compile(await readFile(new URL('../../../node_modules/ghostty-web/ghostty-vt.wasm', import.meta.url)));
});

async function term(cols: number, rows: number) {
  const g = new Ghostty(await WebAssembly.instantiate(wasm, { env: { log: () => {} } }));
  return g.createTerminal(cols, rows, { scrollbackLimit: 1_000_000 });
}

type T = Awaited<ReturnType<typeof term>>;

function row(t: T, y: number) {
  t.update();
  return t.getLine(y) ?? [];
}

const enc = new TextEncoder();

describe('kitty graphics against the real terminal', () => {
  it('keeps marker cells with their placement colours', async () => {
    const t = await term(20, 6);
    t.write(reserve(0x010203, 3, 2, false, 0));
    const cells = row(t, 0);
    expect(cells.slice(0, 3).every((c) => c.codepoint === MARKER && c.width === 1)).toBe(true);
    expect(markerKey(cells[1])).toBe(0x010203);
    expect(cells.slice(0, 3).map((c) => [c.bg_r, c.bg_g, c.bg_b])).toEqual([[0, 0, 0], [0, 0, 1], [0, 0, 2]]);
    const second = row(t, 1);
    expect(second[0].codepoint).toBe(MARKER);
    expect(second[0].bg_r).toBe(1);
    expect(cells[3].codepoint).not.toBe(MARKER);
  });

  it('moves the cursor after the last row and keeps the pen', async () => {
    const t = await term(20, 6);
    t.write('ab\x1b[31m');
    t.write(reserve(7, 4, 3, false, 2));
    t.write('X');
    t.update();
    expect(t.getCursor().y).toBe(2);
    expect(t.getCursor().x).toBe(2 + 4 + 1);
    const x = row(t, 2)[6];
    expect(x.codepoint).toBe('X'.codePointAt(0));
    expect([x.fg_r, x.fg_g, x.fg_b]).not.toEqual([0, 0, 7]);
    expect(row(t, 0)[2].codepoint).toBe(MARKER);
    expect(row(t, 2)[2].codepoint).toBe(MARKER);
  });

  it('keeps the pen colours after an image placed through the filter', async () => {
    const t = await term(20, 6);
    const g = new KittyGraphics({ cell: () => ({ width: 8, height: 16 }), cols: () => 20, cursorX: () => t.getCursor().x, write: (b) => t.write(b), reply: () => {}, replaying: () => false, changed: () => {} });
    const through = (s: string) => g.feed(enc.encode(s), (c) => t.write(c));
    const pixel = btoa('\x01'.repeat(16 * 16 * 4));
    vi.stubGlobal('createImageBitmap', async () => ({ width: 16, height: 16, close() {} }));
    through('\x1b[38;5;196;42mA');
    through(`\x1b_Ga=T,f=32,s=16,v=16,i=1,q=2;${pixel}\x1b\\`);
    await vi.waitFor(() => expect(g.placements.size).toBe(1));
    through('B');
    t.update();
    const cells = row(t, 0);
    const b = cells.find((c) => c.codepoint === 'B'.codePointAt(0))!;
    const a = cells[0];
    expect([b.fg_r, b.fg_g, b.fg_b]).toEqual([a.fg_r, a.fg_g, a.fg_b]);
    expect([b.bg_r, b.bg_g, b.bg_b]).toEqual([a.bg_r, a.bg_g, a.bg_b]);
    vi.unstubAllGlobals();
  });

  it('scrolls the text and the rows into scrollback together', async () => {
    const t = await term(20, 4);
    t.write('\r\n\r\n\r\n');
    t.write(reserve(9, 2, 3, false, 0));
    t.write('\r\n');
    t.update();
    expect(t.getScrollbackLength()).toBeGreaterThan(0);
    const all: number[] = [];
    for (let i = 0; i < t.getScrollbackLength(); i++) all.push(...(t.getScrollbackLine(i) ?? []).filter((c) => c.codepoint === MARKER).map((c) => c.bg_r));
    for (let y = 0; y < 4; y++) all.push(...row(t, y).filter((c) => c.codepoint === MARKER).map((c) => c.bg_r));
    expect(all.filter((r) => r === 0)).toHaveLength(2);
    expect(all.filter((r) => r === 2)).toHaveLength(2);
  });

  it('leaves the rest of the rows it scrolls in without a colour', async () => {
    const t = await term(8, 4);
    t.write('\r\n\r\n\r\n');
    t.write(reserve(9, 2, 3, false, 0));
    for (const y of [1, 2, 3]) expect(row(t, y).slice(2).map((c) => [c.bg_r, c.bg_g, c.bg_b])).toEqual(row(t, 0).slice(2).map((c) => [c.bg_r, c.bg_g, c.bg_b]));
  });

  it('leaves the cursor in place for a still image', async () => {
    const t = await term(20, 6);
    t.write('\x1b[2;3H');
    t.write(reserve(5, 3, 2, true, 2));
    t.update();
    expect(t.getCursor()).toMatchObject({ x: 2, y: 1 });
  });

  it('draws a transmitted image through the whole pipeline', async () => {
    const t = await term(40, 10);
    let placed = 0;
    const host: KittyHost = {
      cell: () => ({ width: 8, height: 16 }),
      cols: () => 40,
      cursorX: () => {
        t.update();
        return t.getCursor().x;
      },
      write: (b) => {
        placed++;
        t.write(b);
      },
      reply: () => {},
      replaying: () => false,
      changed: () => {},
    };
    const g = new KittyGraphics(host);
    const raw = btoa(String.fromCharCode(...new Uint8Array(16 * 32 * 4).fill(200)));
    const apc = `\x1b_Ga=T,f=32,s=16,v=32,i=5;${raw}\x1b\\`;
    g.feed(enc.encode(`hi${apc}ok`), (c) => t.write(c));
    expect(placed).toBe(1);
    t.update();
    expect(row(t, 0)[0].codepoint).toBe('h'.codePointAt(0));
    expect(row(t, 0)[2].codepoint).toBe(MARKER);
    expect(row(t, 1)[2].codepoint).toBe(MARKER);
    expect(row(t, 1)[4].codepoint).toBe('o'.codePointAt(0));
    expect(t.getCursor().y).toBe(1);
    g.reset();
  });

  it('leaves the application saved cursor alone', async () => {
    const t = await term(20, 10);
    t.write('\x1b[3;5H\x1b7\x1b[6;1H');
    t.write(reserve(5, 4, 3, false, 0));
    t.write('\x1b8');
    t.update();
    expect(t.getCursor()).toMatchObject({ x: 4, y: 2 });
  });

  it('lays rows out in one column when the cursor is at the end of a full line', async () => {
    const t = await term(10, 6);
    t.write('0123456789');
    t.write(reserve(5, 1, 2, false, 9));
    t.update();
    expect(row(t, 0)[9].codepoint).toBe(MARKER);
    expect(row(t, 1)[9].codepoint).toBe(MARKER);
    expect(row(t, 1)[0].codepoint).not.toBe(MARKER);
  });

  it('lays rows out below a scroll region', async () => {
    const t = await term(10, 10);
    t.write('\x1b[1;4r\x1b[6;1H');
    t.write(reserve(5, 2, 3, false, 0));
    t.update();
    for (const y of [5, 6, 7]) expect(row(t, y)[0].codepoint).toBe(MARKER);
  });
});
