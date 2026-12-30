import { afterEach, describe, expect, it, vi } from 'vitest';
import { Pen } from '../terminal/kittypen';

const enc = new TextEncoder();
const unit = '\x1b7\x1b[31mtext\x1b8\x1b[?1049h\x1b[s\x1b[u\x1b[?1049l\r\n';

afterEach(() => vi.restoreAllMocks());

function work(copies: number, size: number) {
  const body = enc.encode(unit.repeat(copies));
  const decode = vi.spyOn(TextDecoder.prototype, 'decode');
  const scan = vi.spyOn(Uint8Array.prototype, 'indexOf');
  const tails = vi.spyOn(Uint8Array.prototype, 'slice');
  const p = new Pen();
  for (let i = 0; i < body.length; i += size) p.feed(body.subarray(i, i + size));
  const out = { decode: decode.mock.calls.length, scan: scan.mock.calls.length, tails: tails.mock.calls.length, restore: p.restore() };
  vi.restoreAllMocks();
  return out;
}

describe('kitty pen work', () => {
  it('decodes each colour sequence once, whatever the chunking', () => {
    expect(work(200, 7).decode).toBe(600);
    expect(work(200, 1).decode).toBe(600);
    expect(work(200, 1 << 20).decode).toBe(600);
  });

  it('scales linearly with output, in big chunks and one byte at a time', () => {
    for (const size of [64, 1]) {
      const one = work(100, size);
      const ten = work(1000, size);
      expect(ten.decode).toBe(10 * one.decode);
      expect(ten.scan).toBeLessThanOrEqual(10 * one.scan + 20);
      expect(ten.tails).toBeLessThanOrEqual(10 * one.tails + 20);
    }
  });

  it('keeps the same pen whatever the chunking', () => {
    expect(work(50, 1).restore).toBe(work(50, 1 << 20).restore);
  });
});
