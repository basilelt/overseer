import { describe, expect, it } from 'vitest';
import { folded } from './mock';
import { beside, fullText, mark, partsOf } from './pastes';

const paste = (at: number, lines: number, text: string) => ({ at, lines, text, truncated: false });

describe('pasted text', () => {
  it('splits a message around its pastes', () => {
    const text = `see\n${mark(1, 2)}\nand ${mark(2, 1)}`;
    const pastes = [paste(4, 2, 'one\ntwo'), paste(text.indexOf(mark(2, 1)), 1, 'three')];
    expect(partsOf({ text, pastes })).toEqual([{ text: 'see\n' }, { paste: pastes[0] }, { text: '\nand ' }, { paste: pastes[1] }]);
    expect(fullText({ text, pastes })).toBe('see\none\ntwo\nand three');
  });

  it('leaves a mark alone when the user typed it', () => {
    const text = `what is ${mark(1, 2)}?\n${mark(1, 2)}`;
    expect(partsOf({ text: mark(1, 2) })).toEqual([{ text: mark(1, 2) }]);
    expect(fullText({ text, pastes: [paste(text.lastIndexOf('['), 2, 'a\nb')] })).toBe(`what is ${mark(1, 2)}?\na\nb`);
    expect(partsOf({})).toEqual([]);
  });

  it('drops only the line break beside a paste', () => {
    expect(beside('\n a\n', false, false)).toBe(' a');
    expect(beside('\n a\n', true, true)).toBe('\n a\n');
    expect(beside('\n', false, false)).toBe('');
  });

  it('folds and cuts a message sent in the demo like the daemon does', () => {
    const long = Array.from({ length: 11 }, (_, i) => `row ${i}`).join('\n');
    expect(folded('short\none')).toEqual({ text: 'short\none' });
    expect(folded(long).text).toBe('[Pasted text #1 +11 lines]');
    expect(fullText(folded(long))).toBe(long);
    expect(folded('\u00e9'.repeat(401)).pastes).toHaveLength(1);
    const [kept] = folded('a' + '\u00e9'.repeat(10_000)).pastes!;
    expect([kept.text.length, kept.truncated]).toEqual([8192, true]);
    expect(folded('a'.repeat(16_384)).pastes![0].truncated).toBe(false);
  });
});
