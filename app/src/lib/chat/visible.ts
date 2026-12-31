const UNSEEN = /\u{1f3f4}\u{e0067}\u{e0062}(?:\u{e0065}\u{e006e}\u{e0067}|\u{e0073}\u{e0063}\u{e0074}|\u{e0077}\u{e006c}\u{e0073})\u{e007f}|[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f\u2028\u2029\ufff9-\ufffb]|\r(?!\n|$|<\/span>)|\p{Default_Ignorable_Code_Point}|\u2800+|[\u{13430}-\u{1343f}\u{16fe4}\u{1d159}]/gu;

const code = (c: string) => `\\u${c.codePointAt(0)!.toString(16).padStart(4, '0')}`;

const FLAG = '\u{1f3f4}';
const JOINER = /[\u200c\u200d]/;
const VARIANT = /[\ufe00-\ufe0f\u{e0100}-\u{e01ef}]/u;
const JOINS = /[\u0620-\u0dff]|(?![\p{Script=Latin}\p{Script=Greek}\p{Script=Cyrillic}\p{Script=Armenian}\p{Script=Georgian}\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}\p{Script=Common}\p{Script=Inherited}])[\p{L}\p{M}]/u;
const PICTURE = /[\p{Extended_Pictographic}\p{Emoji_Modifier}\ufe0f\u20e3]/u;
/** Scripts written without spaces, where a zero width space tells the words apart. */
const WRAPS = /(?!\u200b)[\p{Script=Khmer}\p{Script=Thai}\p{Script=Lao}\p{Script=Myanmar}\p{Script=Tibetan}]/u;
const BRAILLE = /[\u2801-\u28ff]/;
const TAG = /<[^>]*>/;
/** A row of blank cells alone, in a comment or in a frame: nothing there can be a name or an argument. */
const EMPTY_ROW = /^\s*(?:#|[\u2500-\u257f\u2800])[\s\u2500-\u257f\u2800]*$/;
const VARIES = /(?![\u0000-\u00a8\u00aa-\u00ad\u00af-\u00ff])[\p{S}\u{1d400}-\u{1d7ff}\p{Emoji}\p{Script=Han}\p{Script=Myanmar}\p{Script=Phags_Pa}\p{Script=Manichaean}\p{Script=Egyptian_Hieroglyphs}\p{Script=Khitan_Small_Script}\u2010-\u205e\u2100-\u214f\u3000-\u303f\uff01-\uff5e]/u;

const next = (s: string, at: number): string => (at < s.length ? String.fromCodePoint(s.codePointAt(at)!) : '');

function charBefore(s: string, at: number): string {
  const two = s.slice(Math.max(0, at - 2), at);
  return (two.codePointAt(0) ?? 0) > 0xffff ? two : two.slice(-1);
}

/** Joiners, variants and vowel separators are part of emoji and of some scripts: only where neither expects them are they out of place. */
function expected(s: string, c: string, at: number, emptyRow: (at: number) => boolean): boolean {
  if (c.startsWith(FLAG)) return true;
  const before = charBefore(s, at);
  const after = next(s, at + c.length);
  if (JOINER.test(c)) return !JOINER.test(before) && (JOINS.test(before) || JOINS.test(after) || (PICTURE.test(before) && PICTURE.test(after)));
  if (VARIANT.test(c)) return after === '\u20e3' || VARIES.test(before);
  if (/[\u180b-\u180f]/.test(c)) return /[\u1820-\u18aa]/.test(before);
  if (c === '\u200b') return WRAPS.test(before) && !/\w/.test(after);
  if (c.startsWith('\u2800')) return BRAILLE.test(before) || BRAILLE.test(after) || emptyRow(at);
  if (c === '\u{16fe4}') return /\p{Script=Khitan_Small_Script}/u.test(before);
  if (c >= '\u{13430}' && c <= '\u{1343f}') return /\p{Script=Egyptian_Hieroglyphs}/u.test(before) || /\p{Script=Egyptian_Hieroglyphs}/u.test(after);
  if (c === '\u034f') return /[\u0591-\u05c7]/.test(before);
  return false;
}

/** Whether the line around a blank braille cell is a row of a drawing; `test` runs once per line. */
function rows(s: string, test: (line: string) => boolean): (at: number) => boolean {
  let end = -1;
  let row = false;
  return (at) => {
    if (at < end) return row;
    end = s.indexOf('\n', at);
    if (end < 0) end = s.length;
    return (row = test(s.slice(s.lastIndexOf('\n', at) + 1, end)));
  };
}

function swap(s: string, as: (c: string) => string, row: (line: string) => boolean): string {
  const emptyRow = rows(s, row);
  return s.replace(UNSEEN, (c, at: number) => (expected(s, c, at, emptyRow) ? c : [...c].map(as).join('')));
}

/** Spells out the characters that would not show, or would reorder the text around them. */
export function visible(s: string): string {
  const drawing = s.includes('\u2800') && BRAILLE.test(s);
  return swap(s, code, (line) => drawing && /^\u2800+\r?$/.test(line));
}

export const hidden = (s: string): boolean => visible(s) !== s;

/**
 * The same for escaped or highlighted HTML, as marks that stand out from the text of the file. It gets one line at a time,
 * so it cannot tell whether other rows of the drawing follow.
 */
export const visibleHtml = (html: string): string =>
  swap(html, (c) => `<span class="unseen">${code(c)}</span>`, (line) => EMPTY_ROW.test(line.split(TAG).join('')));
