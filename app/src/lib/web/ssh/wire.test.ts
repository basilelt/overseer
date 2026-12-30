import { describe, expect, it } from 'vitest';
import { Reader, WireError, Writer, concat, equalBytes, fromBase64, fromUtf8, stripLeadingZeros, toBase64, utf8 } from './wire';

describe('wire writer and reader', () => {
  it('round-trips uint32, bool, strings and name lists', () => {
    const b = new Writer().u8(7).bool(true).u32(0xdeadbeef).string('héllo').string(Uint8Array.of(1, 2)).nameList(['a', 'b']).nameList([]).finish();
    const r = new Reader(b);
    expect(r.u8()).toBe(7);
    expect(r.bool()).toBe(true);
    expect(r.u32()).toBe(0xdeadbeef);
    expect(r.text()).toBe('héllo');
    expect(Array.from(r.string())).toEqual([1, 2]);
    expect(r.nameList()).toEqual(['a', 'b']);
    expect(r.nameList()).toEqual([]);
    expect(r.remaining).toBe(0);
  });

  it('grows its buffer past the initial size', () => {
    const w = new Writer(2);
    w.raw(new Uint8Array(1000).fill(5));
    expect(w.length).toBe(1000);
    expect(w.finish()).toHaveLength(1000);
  });

  it('encodes mpints per RFC 4251', () => {
    expect(Array.from(new Writer().mpint(new Uint8Array()).finish())).toEqual([0, 0, 0, 0]);
    expect(Array.from(new Writer().mpint(Uint8Array.of(0, 0, 0x7f)).finish())).toEqual([0, 0, 0, 1, 0x7f]);
    expect(Array.from(new Writer().mpint(Uint8Array.of(0x80, 1)).finish())).toEqual([0, 0, 0, 3, 0, 0x80, 1]);
    expect(Array.from(new Writer().mpint(Uint8Array.of(0, 0)).finish())).toEqual([0, 0, 0, 0]);
  });

  it('decodes mpints and rejects negative ones', () => {
    expect(Array.from(new Reader(new Writer().mpint(Uint8Array.of(0x80, 1)).finish()).mpint())).toEqual([0x80, 1]);
    expect(() => new Reader(Uint8Array.of(0, 0, 0, 1, 0x80)).mpint()).toThrow(WireError);
  });

  it('throws on truncated input instead of reading past the end', () => {
    expect(() => new Reader(Uint8Array.of(0, 0)).u32()).toThrow('truncated');
    expect(() => new Reader(Uint8Array.of(0, 0, 0, 9, 1)).string()).toThrow('truncated');
    expect(() => new Reader(new Uint8Array()).u8()).toThrow(WireError);
    expect(() => new Reader(Uint8Array.of(0xff, 0xff, 0xff, 0xff)).string()).toThrow(WireError);
  });

  it('reads the rest of the buffer', () => {
    const r = new Reader(Uint8Array.of(1, 2, 3));
    r.u8();
    expect(Array.from(r.rest())).toEqual([2, 3]);
  });
});

describe('byte helpers', () => {
  it('concatenates, compares and strips', () => {
    expect(Array.from(concat(Uint8Array.of(1), new Uint8Array(), Uint8Array.of(2, 3)))).toEqual([1, 2, 3]);
    expect(equalBytes(Uint8Array.of(1, 2), Uint8Array.of(1, 2))).toBe(true);
    expect(equalBytes(Uint8Array.of(1, 2), Uint8Array.of(1, 3))).toBe(false);
    expect(equalBytes(Uint8Array.of(1), Uint8Array.of(1, 2))).toBe(false);
    expect(Array.from(stripLeadingZeros(Uint8Array.of(0, 0, 4)))).toEqual([4]);
  });

  it('round-trips base64 and utf8, including large buffers', () => {
    const big = new Uint8Array(100000).map((_, i) => i % 251);
    expect(Array.from(fromBase64(toBase64(big)))).toEqual(Array.from(big));
    expect(fromUtf8(utf8('é✓'))).toBe('é✓');
  });
});
