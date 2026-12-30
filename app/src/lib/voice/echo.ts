export const ECHO_TAIL_MS = 400;
export const ONSET_MS = 1500;
export const BRIEF_MS = 350;
export const LONG_RUN = 10;
export const WHOLE_WORDS = 8;
export const MAX_ALIGN_WORDS = 200;
export const MAX_SPOKEN_WORDS = 200;

const INTERJECTION = new Set(['yes', 'no', 'stop', 'wait', 'please', 'cancel', 'hold', 'okay', 'ok', 'yeah', 'nope', 'sure', 'thanks', 'now', 'again']);

const HALLUCINATION = [
  /i hope you enjoyed(?: this video)?/g,
  /thank you(?: very much| so much| for watching)?/g,
  /thanks(?: for watching)?/g,
  /(?:please )?(?:like and )?subscribe(?: to (?:my|the) channel)?/g,
  /see you (?:next time|later|soon)/g,
  /bye(?: bye)?/g,
  /the end/g,
  /\byou\b/g,
];
export const silly = (text: string) => HALLUCINATION.reduce((t, re) => t.replace(re, ' '), text.toLowerCase().replace(/[^\p{L}\p{N}']+/gu, ' ')).trim() === '';

const norm = (w: string) =>
  w
    .toLowerCase()
    .normalize('NFKD')
    .replace(/[\u0300-\u036f]/g, '')
    .replace(/[^\p{L}\p{N}]+/gu, '');

const split = (s: string) => s.split(/\s+/).filter((w) => norm(w));

function close(a: string, b: string): boolean {
  if (a === b) return true;
  const max = Math.max(a.length, b.length);
  if (max < 4 || Math.abs(a.length - b.length) > 1) return false;
  const budget = max >= 8 ? 2 : 1;
  const prev = Array.from({ length: b.length + 1 }, (_, j) => j);
  for (let i = 1; i <= a.length; i++) {
    let diag = prev[0];
    prev[0] = i;
    for (let j = 1; j <= b.length; j++) {
      const up = prev[j];
      prev[j] = Math.min(prev[j] + 1, prev[j - 1] + 1, diag + (a[i - 1] === b[j - 1] ? 0 : 1));
      diag = up;
    }
  }
  return prev[b.length] <= budget;
}

function align(t: string[], s: string[]): { hit: boolean[]; at: number[] } {
  const n = t.length;
  const m = s.length;
  const dp = Array.from({ length: n + 1 }, () => new Uint16Array(m + 1));
  for (let i = n - 1; i >= 0; i--)
    for (let j = m - 1; j >= 0; j--) dp[i][j] = close(t[i], s[j]) ? dp[i + 1][j + 1] + 1 : Math.max(dp[i + 1][j], dp[i][j + 1]);
  const hit = new Array<boolean>(n).fill(false);
  const at = new Array<number>(n).fill(-1);
  for (let i = 0, j = 0; i < n && j < m; ) {
    if (close(t[i], s[j]) && dp[i][j] === dp[i + 1][j + 1] + 1) {
      hit[i] = true;
      at[i] = j;
      i++;
      j++;
    } else if (dp[i + 1][j] >= dp[i][j + 1]) i++;
    else j++;
  }
  return { hit, at };
}

const FUNCTION = new Set('a an and are as at be can could do does for from had has have he i if in into is it its of on or our she should so that the their them then there these they this to want was we were what when which will with would you your'.split(' '));

const content = (keys: string[]) => keys.filter((k) => !INTERJECTION.has(k));

function runs(hit: boolean[], at: number[]): [number, number, number][] {
  const out: [number, number, number][] = [];
  for (let i = 0; i < hit.length; i++) {
    if (!hit[i]) continue;
    let end = i;
    let hits = 1;
    for (let j = i + 1; j < hit.length && j - end <= 2; j++) {
      if (!hit[j]) continue;
      if (at[j] - at[end] > 3) break;
      end = j;
      hits++;
    }
    out.push([i, end, hits]);
    i = end;
  }
  return out;
}

function cutLongRuns(words: string[], once: string[]): string[] {
  if (words.length > MAX_ALIGN_WORDS) {
    const tailAt = Math.max(MAX_ALIGN_WORDS, words.length - MAX_ALIGN_WORDS);
    return [...cutLongRuns(words.slice(0, MAX_ALIGN_WORDS), once), ...words.slice(MAX_ALIGN_WORDS, tailAt), ...cutLongRuns(words.slice(tailAt), once)];
  }
  const keys = words.map(norm);
  const heard = [...once, ...once, ...once];
  const { hit, at } = align(keys, heard);
  const echo = new Array<boolean>(words.length).fill(false);
  for (const [from, to, hits] of runs(hit, at)) {
    const len = to - from + 1;
    const whole = len === words.length && len >= WHOLE_WORDS;
    if ((len < LONG_RUN && !whole) || hits < len * 0.85) continue;
    let end = to;
    for (let j = to + 1; j <= to + 3 && j < keys.length; j++) if (close(keys[j], heard[at[to] + j - to] ?? '')) end = j;
    echo.fill(true, from, end + 1);
  }
  const rest = words.filter((_, i) => !echo[i]);
  const stray = rest.length <= 1 && rest.length < words.length && rest.every((w) => norm(w).length < 4 && !INTERJECTION.has(norm(w)));
  return stray ? [] : rest;
}

/** Removes what can only be the reply heard back: at least ten of its words in a row, or nothing but its words. */
export function stripEcho(transcript: string, spoken: string): string {
  const once = split(spoken).slice(0, MAX_SPOKEN_WORDS).map(norm);
  const words = split(transcript);
  if (!words.length || !once.length) return transcript.trim();
  const rest = cutLongRuns(words, once);
  return rest.length === words.length ? transcript.trim() : rest.join(' ');
}

function opens(keys: string[], reply: string[]): boolean {
  const first = reply.slice(0, keys.length + 2);
  const hits = align(keys, first).hit.filter(Boolean).length;
  return hits >= 2 && hits >= keys.length * 0.6;
}

export interface Heard {
  /** When the sound started, not when the recording did. */
  from: number;
  /** How long the sound went on after it was detected, which is when the reply was cut off. */
  after: number;
}

export interface Judged {
  text: string;
  /** Not sent because it sounds like the reply; the user can still send it. */
  ignored: string;
}

export class EchoGuard {
  private spoken = '';
  private from = 0;
  private until = 0;

  constructor(private now: () => number = Date.now) {}

  begin(text: string) {
    this.spoken = text;
    this.from = this.now();
    this.until = Infinity;
  }

  started() {
    if (this.until === Infinity) this.from = this.now();
  }

  end() {
    if (this.until === Infinity) this.until = this.now();
  }

  private echoes(text: string, h: Heard): boolean {
    const keys = split(text).map(norm);
    const reply = split(this.spoken).slice(0, MAX_SPOKEN_WORDS).map(norm);
    if (!keys.length) return false;
    const words = content(keys);
    if (h.from >= this.until) return h.after <= BRIEF_MS && !this.spoken.includes('?') && words.length >= 2 && near(keys, reply.slice(-keys.length - 1));
    const elapsed = (h.from - this.from) / 1000;
    const early = elapsed * 1000 < ONSET_MS;
    if (early && keys.length <= 6 && opens(keys, reply)) return true;
    if (h.after > BRIEF_MS) return false;
    if (silly(text)) return true;
    if (early) return !INTERJECTION.has(keys[0]) || keys[0] === reply[0];
    if (!words.length || words.length < keys.length || keys.length > 4) return false;
    const around = reply.slice(Math.max(0, Math.floor(elapsed * 1.5) - 2), Math.ceil(elapsed * 4) + 3);
    const echoed = keys.filter((k) => near([k], around));
    // An answer to a question may be a word of it: only a scrap without one is its echo.
    if (this.spoken.includes('?') && echoed.some((k) => !FUNCTION.has(k))) return false;
    return echoed.length * 2 >= keys.length;
  }

  judge(transcript: string, h: Heard): Judged {
    const text = transcript.trim();
    if (!this.spoken || !text || h.from >= this.until + ECHO_TAIL_MS) return { text, ignored: '' };
    const rest = h.from < this.until ? stripEcho(text, this.spoken) : text;
    return rest && this.echoes(rest, h) ? { text: '', ignored: rest } : { text: rest, ignored: '' };
  }
}

const near = (keys: string[], reply: string[]) => keys.every((k) => reply.some((r) => close(k, r)));
