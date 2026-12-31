import { describe, expect, it } from 'vitest';
import { folded } from './mock';
import { beside, fullText, partsOf } from './pastes';

const pastes = [
  { text: 'one\ntwo', truncated: false },
  { text: 'three', truncated: true },
];

describe('pasted text', () => {
  it('splits a message around its pastes, in their order', () => {
    const e = { text: 'see\n[Pasted text #2 +1 lines]\nand [Pasted text #1 +2 lines]', pastes };
    expect(partsOf(e)).toEqual([{ text: 'see\n' }, { paste: pastes[1], lines: 1 }, { text: '\nand ' }, { paste: pastes[0], lines: 2 }]);
    expect(fullText(e)).toBe('see\nthree\nand one\ntwo');
  });

  it('leaves a mark alone when the user typed it', () => {
    const text = 'what is [Pasted text #1 +2 lines]?';
    expect(partsOf({ text })).toEqual([{ text }]);
    expect(fullText({ text: '[Pasted text #7 +2 lines]', pastes })).toBe('[Pasted text #7 +2 lines]');
    expect(partsOf({})).toEqual([]);
  });

  it('drops only the line break beside a paste', () => {
    expect(beside('\n a\n', false, false)).toBe(' a');
    expect(beside('\n a\n', true, true)).toBe('\n a\n');
    expect(beside('\n', false, false)).toBe('');
  });

  it('folds a message sent in the demo like the daemon does', () => {
    const long = Array.from({ length: 11 }, (_, i) => `row ${i}`).join('\n');
    expect(folded('short\none')).toEqual({ text: 'short\none' });
    expect(folded(long).text).toBe('[Pasted text #1 +11 lines]');
    expect(fullText(folded(long))).toBe(long);
    expect(folded('é'.repeat(401)).pastes).toHaveLength(1);
  });
});
