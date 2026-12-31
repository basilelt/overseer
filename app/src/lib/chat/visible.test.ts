import hljs from 'highlight.js';
import { describe, expect, it, vi } from 'vitest';
import { hidden, visible, visibleHtml } from './visible';

describe('characters that do not show', () => {
  it.each([
    ['a\u202eb', 'a\\u202eb'],
    ['pass\u200bword', 'pass\\u200bword'],
    ['is\u200dAdmin', 'is\\u200dAdmin'],
    ['\u2066x\u2069', '\\u2066x\\u2069'],
    ['a\rb', 'a\\u000db'],
    ['\u200dabc', '\\u200dabc'],
    ['a\u200d\u200db', 'a\\u200d\\u200db'],
    ['é\u200dx', 'é\\u200dx'],
    ['a\u180eb\u034fc', 'a\\u180eb\\u034fc'],
    ['a\ufe0fb', 'a\\ufe0fb'],
    ['a\u{e0100}\u{e0101}', 'a\\ue0100\\ue0101'],
    ['😀\u{e0100}\u{e0101}\u{e0102}', '😀\u{e0100}\\ue0101\\ue0102'],
    ['a\u{e0061}', 'a\\ue0061'],
    ['é\ufe0fz', 'é\\ufe0fz'],
    ['e\u0301\ufe01', 'e\u0301\\ufe01'],
    ['д\u{e0101}', 'д\\ue0101'],
    ['«\ufe0f', '«\\ufe0f'],
    ['é\u200dà', 'é\\u200dà'],
    ['日\u200c本', '日\\u200c本'],
    ['🏴\u{e0061}\u{e0062}', '🏴\\ue0061\\ue0062'],
    ['🏴\u{e0067}\u{e0062}\u{e0065}\u{e006e}\u{e0067}', '🏴\\ue0067\\ue0062\\ue0065\\ue006e\\ue0067'],
    ['a\u180bb', 'a\\u180bb'],
    ['ក\u200b\u200bខ', 'ក\u200b\\u200bខ'],
    ['ก\u200bx', 'ก\\u200bx'],
    ['a\u2800\u2800b', 'a\\u2800\\u2800b'],
    ['\u2800x', '\\u2800x'],
    ['sh \u2800', 'sh \\u2800'],
    ['. ./\u2800', '. ./\\u2800'],
    ['src/\u2800.ts', 'src/\\u2800.ts'],
    ['\u2800', '\\u2800'],
    ['x \u2800 y', 'x \\u2800 y'],
    ['a\u{13430}b', 'a\\u13430b'],
    ['a\u{1d159}b', 'a\\u1d159b'],
    ['a\u{16fe4}b', 'a\\u16fe4b'],
  ])('spells out %j', (s, out) => {
    expect(visible(s)).toBe(out);
    expect(hidden(s)).toBe(true);
  });

  it.each(['plain text\twith a tab', 'CRLF line\r', 'é 日本語 👩‍💻 ❤️ ❤️‍🔥 1️⃣ 🏴\u{e0067}\u{e0062}\u{e0065}\u{e006e}\u{e0067}\u{e007f}', 'می‌خواهم', 'PDF\u200cها 5\u200cام', 'ᠬᠠᠷ\u180eᠠ', 'לַ\u034fיְ', '葛\u{e0100}城', '🏴\u{e0067}\u{e0062}\u{e0073}\u{e0063}\u{e0074}\u{e007f}!', '©️ ™️ ℹ️ ㊗️ ∩︀', '👨🏽‍🚀 🏳️‍🌈 👁️‍🗨️', 'ក្រុម\u200cខ្មែរ', 'ᠠ\u180b', 'မ\ufe00', 'សូម\u200bអរគុណ', 'ภาษา\u200bไทย ลาว\u200b, བོད\u200b', '⠓⠊\u2800⠞', '⠀⠀⠀⣀⣤⣶⠀⠀⠀⣿⠀⠀', 'x\n⠀⠀⠀\r\n⣿', '𝒜\ufe00', '\u{13000}\u{13430}\u{13001}', '\u{18b00}\u{16fe4}'])('leaves %j alone', (s) => {
    expect(visible(s)).toBe(s);
    expect(hidden(s)).toBe(false);
  });

  it('marks every character that Unicode calls invisible, alone in a word', () => {
    const missed: string[] = [];
    for (let c = 0; c <= 0x10ffff; c++) {
      const s = String.fromCodePoint(c);
      if (/\p{Default_Ignorable_Code_Point}/u.test(s) && !hidden(`a${s}b`)) missed.push(c.toString(16));
    }
    expect(missed).toEqual([]);
  });

  it('leaves the blank rows of a drawing alone in highlighted code', () => {
    for (const row of ['⠀⠀⠀', '<span class="hljs-string">⠀⠀⠀</span>', '<span class="hljs-comment"># ⠀⠀⠀</span>', '│⠀⠀⠀│\r', '  <span class="hljs-comment"># │⠀⠀│</span>']) expect(visibleHtml(row)).toBe(row);
  });

  it.each([
    ['typescript', 'if\u2800(admin) {'],
    ['typescript', 'return\u280042;'],
    ['typescript', 'return\u2800"x";'],
    ['typescript', 'line.split("\u2800")'],
    ['bash', 'sudo\u2800"$x"'],
    ['bash', 'sh \u2800'],
    ['python', 'return\u2800None'],
    ['bash', '. ./\u2800'],
    ['bash', '. "./\u2800"'],
    ['bash', './\u2800 &'],
    ['bash', '$(\u2800)'],
    ['bash', '! \u2800 ;'],
    ['json', '"\u2800": "\u2800",'],
    ['javascript', '(["\u2800"])'],
    ['python', '"\u2800\u2800\u2800",'],
    ['python', '"a"\u2800if y'],
  ])('marks a blank cell in highlighted %s: %j', (language, line) => {
    const html = hljs.highlight(line, { language }).value;
    expect(visibleHtml(html)).toContain('<span class="unseen">\\u2800</span>');
  });

  it('looks for the rest of a drawing once, however many blank rows it has', () => {
    const tests = vi.spyOn(RegExp.prototype, 'test');
    const count = (rows: number) => {
      tests.mockClear();
      visible('\u2800\n'.repeat(rows));
      return tests.mock.contexts.filter((re) => (re as RegExp).source === '[\\u2801-\\u28ff]').length - 2 * rows;
    };
    expect([count(10), count(1000)]).toEqual([1, 1]);
    tests.mockRestore();
  });

  it('looks at a long line once, however many blank cells it has', () => {
    const line = 'a\u2800 '.repeat(20_000);
    const slices = vi.spyOn(String.prototype, 'lastIndexOf');
    visibleHtml(line);
    const n = slices.mock.calls.length;
    slices.mockRestore();
    expect(n).toBe(1);
  });

  it('marks them in highlighted code without touching its tags', () => {
    expect(visibleHtml('<span class="hljs-string">"\u202e"</span>')).toBe('<span class="hljs-string">"<span class="unseen">\\u202e</span>"</span>');
    expect(visibleHtml('<span class="hljs-comment"># x\r</span>')).toBe('<span class="hljs-comment"># x\r</span>');
  });
});
