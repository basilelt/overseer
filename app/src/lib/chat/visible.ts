const UNSEEN = /[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f\u00ad\u061c\u115f\u1160\u200b\u200e\u200f\u2028-\u202e\u2060-\u206f\u3164\ufeff\uffa0\u{e0000}-\u{e007f}]|\r(?!\n|$|<\/span>)|[\u200c\u200d]/gu;

const code = (c: string) => `\\u${c.codePointAt(0)!.toString(16).padStart(4, '0')}`;

/** Joiners belong inside emoji and some scripts; only next to plain ASCII are they out of place. */
const swap = (s: string, as: (c: string) => string): string =>
  s.replace(UNSEEN, (c, at: number) => ((c === '\u200c' || c === '\u200d') && !(s.charCodeAt(at - 1) < 128) ? c : as(c)));

/** Spells out the characters that would not show, or would reorder the text around them. */
export const visible = (s: string): string => swap(s, code);

export const hidden = (s: string): boolean => visible(s) !== s;

/** The same for escaped or highlighted HTML, as marks that stand out from the text of the file. */
export const visibleHtml = (html: string): string => swap(html, (c) => `<span class="unseen">${code(c)}</span>`);
