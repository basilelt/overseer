const UNSEEN =
  /[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f\u00ad\u034f\u061c\u115f\u1160\u180e\u200b\u200e\u200f\u2028-\u202e\u2060-\u206f\u3164\ufeff\uffa0]|\r(?!\n|$|<\/span>)|[\u200c\u200d]|[\ufe00-\ufe0f\u{e0100}-\u{e01ef}]|(?<!\u{1f3f4}[\u{e0020}-\u{e007e}]{0,6})[\u{e0000}-\u{e007f}]/gu;

const code = (c: string) => `\\u${c.codePointAt(0)!.toString(16).padStart(4, '0')}`;

const JOINER = /[\u200c\u200d]/;
// Anchored at both ends: V8 14.6 never matches a class of astral characters followed by a lone `$`.
const VARIANT = /^[\ufe00-\ufe0f\u{e0100}-\u{e01ef}]$/u;
const JOINS = /[\u0620-\u0dff]/;

function charBefore(s: string, at: number): string {
  const two = s.slice(Math.max(0, at - 2), at);
  return (two.codePointAt(0) ?? 0) > 0xffff ? two : two.slice(-1);
}

/** Joiners, variants and vowel separators are part of emoji and of some scripts: only where neither expects them are they out of place. */
function expected(s: string, c: string, at: number): boolean {
  const before = s[at - 1] ?? '';
  const after = s[at + c.length] ?? '';
  const ascii = before < '\u0080';
  if (JOINER.test(c)) return !JOINER.test(before) && (JOINS.test(before) || JOINS.test(after) || (!ascii && !/\w/.test(after)));
  if (VARIANT.test(c)) return after === '\u20e3' || (!ascii && !JOINER.test(before) && !VARIANT.test(charBefore(s, at)));
  if (c === '\u180e') return /[\u1820-\u18aa]/.test(before);
  if (c === '\u034f') return /[\u0591-\u05c7]/.test(before);
  return false;
}

const swap = (s: string, as: (c: string) => string): string => s.replace(UNSEEN, (c, at: number) => (expected(s, c, at) ? c : as(c)));

/** Spells out the characters that would not show, or would reorder the text around them. */
export const visible = (s: string): string => swap(s, code);

export const hidden = (s: string): boolean => visible(s) !== s;

/** The same for escaped or highlighted HTML, as marks that stand out from the text of the file. */
export const visibleHtml = (html: string): string => swap(html, (c) => `<span class="unseen">${code(c)}</span>`);
