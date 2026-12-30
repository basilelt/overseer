import { describe, expect, it } from 'vitest';
import { concat, encodeWav } from './wav';

describe('wav', () => {
  it('writes a 16-bit mono header and clamps samples', () => {
    const out = encodeWav(new Float32Array([0, 1, -1, 2]), 16000);
    const v = new DataView(out.buffer);
    expect(String.fromCharCode(...out.slice(0, 4))).toBe('RIFF');
    expect(String.fromCharCode(...out.slice(8, 16))).toBe('WAVEfmt ');
    expect(v.getUint32(24, true)).toBe(16000);
    expect(v.getUint32(40, true)).toBe(8);
    expect(v.getInt16(46, true)).toBe(0x7fff);
    expect(v.getInt16(48, true)).toBe(-0x8000);
    expect(v.getInt16(50, true)).toBe(0x7fff);
    expect(out.length).toBe(52);
  });

  it('joins chunks in order', () => {
    expect([...concat([new Float32Array([1, 2]), new Float32Array([]), new Float32Array([3])])]).toEqual([1, 2, 3]);
  });
});
