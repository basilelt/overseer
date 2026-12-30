// Port of src/redact.rs, which masks the logs of the server and the desktop app. tests/fixtures/redact.json holds both to the same output.
const MASK = '***';
const START = /:\/\/|bearer(?=[ \t])|token|passw(?:or)?d|passphrase|secret(?:[_-]?key)?|(?:api|access|private)[_-]?key|authorization|cookie|github_pat_|gh[pousr]_|glpat-|xox[abprs]-|sk-|AKIA|ASIA/gi;
const PREFIX = /^(?:github_pat_|gh[pousr]_|glpat-|xox[abprs]-|sk-|AKIA|ASIA)$/;
const LEAST: Record<string, number> = { glp: 16, xox: 10, 'sk-': 16 };
const SCHEME = /(?:bearer|basic|token|negotiate|ntlm|apikey)[ \t]+/iy;
const PARAMS = /digest|aws4-|oauth/iy;
const VALUE = /(?:[^\t\n\f\r "',;&}\\]+|\\(?!["']))*/y;
const BLANKS = /[ \t]*/y;
const WORD = /\w/;
const ALNUM = /[A-Za-z0-9]/;

type Span = [start: number, end: number];

function end(re: RegExp, s: string, from: number): number {
  re.lastIndex = from;
  return re.test(s) ? re.lastIndex : from;
}

function restEnd(s: string, key: number, value: number): number {
  const quote = /(["'])[A-Za-z-]*$/.exec(s.slice(Math.max(0, key - 40), key))?.[1];
  let j = value;
  while (j < s.length && s[j] !== '\n' && s[j] !== '\r' && s[j] !== quote) j++;
  if (quote && s[j] === quote) while (j > value && s[j - 1] === '\\') j--;
  return j;
}

function quotedEnd(s: string, start: number, quote: string, depth: number): number {
  let slashes = 0;
  for (let j = start; j < s.length; j++) {
    const c = s[j];
    if (c === '\n' || c === '\r') return j;
    if (c === quote && slashes % (2 * depth + 2) === depth) return j - depth;
    slashes = c === '\\' ? slashes + 1 : 0;
  }
  return s.length;
}

function userinfo(s: string, i: number): Span | null {
  const start = i + 3;
  const at = s.slice(start, end(/[^\t\n\f\r /?#"'<>]*/y, s, start)).lastIndexOf('@');
  if (at < 0) return null;
  if (/(?:https?|wss?)$/i.test(s.slice(Math.max(0, i - 5), i))) return [start, start + at];
  const colon = s.slice(start, start + at).indexOf(':');
  return [colon < 0 ? start + at : start + colon + 1, start + at];
}

function headerEnd(s: string, key: number, value: number): number {
  const name = end(/[A-Za-z0-9-]*/y, s, value);
  const next = end(BLANKS, s, name);
  if (name === value || next === name) return end(VALUE, s, value);
  const last = end(VALUE, s, next);
  return end(PARAMS, s, value) > value || s.slice(next, last).includes('=') ? restEnd(s, key, value) : last;
}

// `Token token="x"` holds named values, `Basic eA==` only padding.
function hasParams(s: string, value: number, last: number): boolean {
  const named = s.slice(value, last).indexOf('=');
  return named >= 0 && (/[^=]/.test(s.slice(value + named, last)) || s[last] === '"' || s[last] === "'");
}

function keyed(s: string, i: number, key: string): Span | null {
  const e = i + key.length;
  const sep = end(BLANKS, s, end(/\\*["']/y, s, e));
  const assigned = s[sep] === '=' || s[sep] === ':';
  const pair = s.slice(sep, sep + 2);
  const value = end(BLANKS, s, sep + (assigned ? 1 : 0) + (pair === '=>' || pair === ':=' ? 1 : 0));
  if (!assigned && !(sep > e && value < s.length && s[value] !== '-' && /(?:^|[^\w-])--[\w-]*$/.test(s.slice(Math.max(0, i - 40), i)))) return null;
  const start = end(SCHEME, s, value);
  const slashes = end(/\\*/y, s, start);
  if (s[slashes] === '"' || s[slashes] === "'") return [slashes + 1, quotedEnd(s, slashes + 1, s[slashes], slashes - start)];
  if (/^authorization$/i.test(key) && start === value) return [start, headerEnd(s, i, value)];
  const last = end(VALUE, s, start);
  if (/^authorization$/i.test(key) && hasParams(s, start, last)) return [start, restEnd(s, i, start)];
  return [start, /^cookie$/i.test(key) && /^[^\n\r=]*=/.test(s.slice(value, value + 1024)) ? restEnd(s, i, value) : last];
}

function prefixed(s: string, i: number, prefix: string): Span | null {
  if (!PREFIX.test(prefix) || ALNUM.test(s[i - 1] ?? '')) return null;
  if (prefix === 'AKIA' || prefix === 'ASIA') {
    const last = end(/[A-Z0-9]*/y, s, i);
    return last === i + 20 && !WORD.test(s[last] ?? '') ? [i, last] : null;
  }
  if (prefix === 'sk-' && s[i - 1] === '_') return null;
  const start = i + prefix.length;
  const last = end(prefix.endsWith('-') ? /[\w-]*/y : /\w*/y, s, start);
  return last - start >= (LEAST[prefix.slice(0, 3)] ?? 1) ? [start, last] : null;
}

function spanAt(s: string, i: number, found: string): Span | null {
  if (found === '://') return userinfo(s, i);
  if (/^bearer$/i.test(found)) {
    if (WORD.test(s[i - 1] ?? '')) return null;
    const start = end(BLANKS, s, i + found.length);
    return [start, end(VALUE, s, start)];
  }
  return /[_-]$|^A[KS]IA$/i.test(found) ? prefixed(s, i, found) : keyed(s, i, found);
}

/** Masks credentials in one pass, so that a long line costs no more than its length. */
export function redact(s: string): string {
  let out = '';
  let last = 0;
  START.lastIndex = 0;
  for (let m = START.exec(s); m; m = START.exec(s)) {
    const span = spanAt(s, m.index, m[0]);
    if (!span) {
      if (START.lastIndex > m.index + 1 && /^A[KS]IA$|[_-]$/i.test(m[0])) START.lastIndex = m.index + 1;
      continue;
    }
    if (span[1] > span[0]) {
      out += s.slice(last, span[0]) + MASK;
      last = span[1];
    }
    START.lastIndex = Math.max(span[1], m.index + m[0].length);
  }
  return out + s.slice(last);
}

export function withoutProxyCommand(s: string): string {
  return s.replace(/( via ProxyCommand) `.*`/g, '$1');
}
