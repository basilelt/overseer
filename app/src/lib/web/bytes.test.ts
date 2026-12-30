import { describe, expect, it } from 'vitest';
import { Buffered, concat, indexOf, text, utf8 } from './bytes';

describe('bytes', () => {
  it('round-trips utf8', () => {
    expect(text(utf8('héllo'))).toBe('héllo');
  });

  it('concatenates parts in order', () => {
    expect([...concat(Uint8Array.of(1), new Uint8Array(0), Uint8Array.of(2, 3))]).toEqual([1, 2, 3]);
  });

  it('finds a needle and reports a miss as -1', () => {
    const hay = utf8('ab\r\n\r\ncd');
    expect(indexOf(hay, utf8('\r\n\r\n'))).toBe(2);
    expect(indexOf(hay, utf8('zz'))).toBe(-1);
    expect(indexOf(hay, utf8('cd'), 5)).toBe(6);
  });

  it('buffers chunks and hands them back as one slice', () => {
    const b = new Buffered();
    b.push(Uint8Array.of(1, 2));
    b.push(new Uint8Array(0));
    b.push(Uint8Array.of(3, 4, 5));
    expect(b.length).toBe(5);
    expect([...b.take(3)]).toEqual([1, 2, 3]);
    expect(b.length).toBe(2);
    expect([...b.peek()]).toEqual([4, 5]);
    expect([...b.takeAll()]).toEqual([4, 5]);
    expect(b.length).toBe(0);
    expect(b.peek().length).toBe(0);
  });
});
