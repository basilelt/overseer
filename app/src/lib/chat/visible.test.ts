import { describe, expect, it } from 'vitest';
import { hidden, visible, visibleHtml } from './visible';

describe('characters that do not show', () => {
  it.each([
    ['a\u202eb', 'a\\u202eb'],
    ['pass\u200bword', 'pass\\u200bword'],
    ['is\u200dAdmin', 'is\\u200dAdmin'],
    ['\u2066x\u2069', '\\u2066x\\u2069'],
    ['a\rb', 'a\\u000db'],
  ])('spells out %j', (s, out) => {
    expect(visible(s)).toBe(out);
    expect(hidden(s)).toBe(true);
  });

  it.each(['plain text\twith a tab', 'CRLF line\r', 'é 日本語 👩‍💻 ❤️', 'می‌خواهم'])('leaves %j alone', (s) => {
    expect(visible(s)).toBe(s);
    expect(hidden(s)).toBe(false);
  });

  it('marks them in highlighted code without touching its tags', () => {
    expect(visibleHtml('<span class="hljs-string">"\u202e"</span>')).toBe('<span class="hljs-string">"<span class="unseen">\\u202e</span>"</span>');
    expect(visibleHtml('<span class="hljs-comment"># x\r</span>')).toBe('<span class="hljs-comment"># x\r</span>');
  });
});
