import { describe, expect, it } from 'vitest';
import { Pen } from './kittypen';

const enc = new TextEncoder();

function pen(...chunks: string[]): string {
  const p = new Pen();
  for (const c of chunks) p.feed(enc.encode(c));
  return p.restore();
}

describe('Pen', () => {
  it('restores to the defaults when nothing was set', () => {
    expect(pen('plain text\r\n')).toBe('\x1b[39;49m');
  });

  it('keeps basic, bright, 256 and true colours of both layers', () => {
    expect(pen('\x1b[31m')).toBe('\x1b[39;49;31m');
    expect(pen('\x1b[92;104m')).toBe('\x1b[39;49;92;104m');
    expect(pen('\x1b[38;5;196;48;5;21m')).toBe('\x1b[39;49;38;5;196;48;5;21m');
    expect(pen('\x1b[38;2;9;8;7m\x1b[48;2;1;2;3m')).toBe('\x1b[39;49;38;2;9;8;7;48;2;1;2;3m');
  });

  it('follows resets', () => {
    expect(pen('\x1b[31;42m\x1b[39m')).toBe('\x1b[39;49;42m');
    expect(pen('\x1b[31;42m\x1b[49m')).toBe('\x1b[39;49;31m');
    expect(pen('\x1b[31;42m\x1b[0m')).toBe('\x1b[39;49m');
    expect(pen('\x1b[31;42m\x1b[m')).toBe('\x1b[39;49m');
    expect(pen('\x1b[31;0;32m')).toBe('\x1b[39;49;32m');
  });

  it('reads colon forms and skips the underline colour', () => {
    expect(pen('\x1b[38:2::1:2:3m')).toBe('\x1b[39;49;38;2;1;2;3m');
    expect(pen('\x1b[48:5:9m')).toBe('\x1b[39;49;48;5;9m');
    expect(pen('\x1b[58;5;3m\x1b[4:3m')).toBe('\x1b[39;49m');
    expect(pen('\x1b[58;2;1;2;3;31m')).toBe('\x1b[39;49;31m');
  });

  it('ignores attributes, other sequences and truncated colours', () => {
    expect(pen('\x1b[1;3;4m\x1b[2J\x1b[?25h\x1b[>4;1m\x1b]0;t\x07')).toBe('\x1b[39;49m');
    expect(pen('\x1b[38;5m')).toBe('\x1b[39;49m');
    expect(pen('\x1b[31 m\x1b[?31m')).toBe('\x1b[39;49m');
  });

  it('reads a sequence split across chunks', () => {
    expect(pen('a\x1b', '[3', '8;2;1;2', ';3mb')).toBe('\x1b[39;49;38;2;1;2;3m');
    expect(pen('\x1b[3')).toBe('\x1b[39;49m');
  });

  it('forgets the pen on a full reset', () => {
    expect(pen('\x1b[31m\x1bc')).toBe('\x1b[39;49m');
  });

  it('forgets everything on reset', () => {
    const p = new Pen();
    p.feed(enc.encode('\x1b[31m\x1b[4'));
    p.reset();
    p.feed(enc.encode('1m'));
    expect(p.restore()).toBe('\x1b[39;49m');
  });
});
