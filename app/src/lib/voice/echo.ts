export const ECHO_TAIL_MS = 400;
export const MIN_RUN = 3;
export const FRAGMENT_WORDS = 3;
export const LONG_WORD = 4;
export const LONG_ECHO = 6;
export const SHORT_TRANSCRIPT = 6;
export const ONSET_MS = 1500;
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
const silly = (text: string) => HALLUCINATION.reduce((t, re) => t.replace(re, ' '), text.toLowerCase().replace(/[^\p{L}\p{N}']+/gu, ' ')).trim() === '';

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

export function stripEcho(transcript: string, spoken: string): string {
  const words = split(transcript);
  if (words.length > MAX_ALIGN_WORDS) {
    const tailAt = Math.max(MAX_ALIGN_WORDS, words.length - MAX_ALIGN_WORDS);
    const head = stripEcho(words.slice(0, MAX_ALIGN_WORDS).join(' '), spoken);
    const tail = stripEcho(words.slice(tailAt).join(' '), spoken);
    return [head, ...words.slice(MAX_ALIGN_WORDS, tailAt), tail].filter(Boolean).join(' ');
  }
  const once = split(spoken).slice(0, MAX_SPOKEN_WORDS).map(norm);
  const ref = [...once, ...once, ...once];
  if (!words.length || !once.length) return transcript.trim();
  const keys = words.map(norm);
  if (silly(transcript)) return '';
  const aligned = align(keys, ref);
  const raw = aligned.hit;
  const step = (i: number) => raw[i] && raw[i + 1] && aligned.at[i + 1] - aligned.at[i] >= 1 && aligned.at[i + 1] - aligned.at[i] <= 3;
  const hit = raw.map((h, i) => h && (step(i) || (i > 0 && step(i - 1))));
  const hits = raw.filter((h, i) => h && !INTERJECTION.has(keys[i])).length;
  if (words.length <= FRAGMENT_WORDS && hits * 2 >= words.length && hits > 0) return '';
  const islands: [number, number][] = [];
  for (let i = 0; i < hit.length; i++) {
    if (!hit[i]) continue;
    let j = i;
    while (j + 1 < hit.length && hit[j + 1]) j++;
    islands.push([i, j]);
    i = j;
  }
  const longs = (a: [number, number]) => keys.slice(a[0], a[1] + 1).filter((k) => k.length >= LONG_WORD).length;
  const solid = (a: [number, number]) => a[1] - a[0] + 1 >= MIN_RUN && (words.length <= SHORT_TRANSCRIPT || a[1] - a[0] + 1 >= 5 || longs(a) >= 2);
  const weighty = (a: [number, number]) => a[1] > a[0] && keys.slice(a[0], a[1] + 1).some((k) => k.length >= LONG_WORD);
  const kept = islands.map(solid);
  for (let moved = true; moved; ) {
    moved = false;
    islands.forEach((cur, n) => {
      if (kept[n] || !weighty(cur)) return;
      const near = (m: number) => kept[m] && (m < n ? cur[0] - islands[m][1] <= 2 : islands[m][0] - cur[1] <= 2);
      if (near(n - 1) || near(n + 1)) moved = kept[n] = true;
    });
  }
  const echo = new Array<boolean>(words.length).fill(false);
  islands.forEach((a, n) => {
    if (!kept[n]) return;
    for (let k = a[0]; k <= a[1]; k++) echo[k] = true;
    const next = islands[n + 1];
    if (next && kept[n + 1] && next[0] - a[1] <= 2) for (let k = a[1]; k < next[0]; k++) echo[k] = true;
  });
  for (let i = 1; i < echo.length; i++) if (!echo[i] && echo[i - 1] && (i === echo.length - 1 || echo[i + 1])) echo[i] = true;
  let tail = echo.length;
  while (tail > 0 && !echo[tail - 1]) tail--;
  if (tail > 0 && echo.length - tail <= 2 && hit.slice(tail).some(Boolean)) echo.fill(true, tail);
  const rest = words.filter((_, i) => !echo[i]);
  return rest.length <= 2 && words.length - rest.length >= LONG_ECHO ? '' : rest.join(' ');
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

  end() {
    if (this.until === Infinity) this.until = this.now() + ECHO_TAIL_MS;
  }

  overlaps(from: number, to: number): boolean {
    return !!this.spoken && from <= this.until && to >= this.from;
  }

  filter(transcript: string, from: number, to: number): string {
    if (!this.overlaps(from, to)) return transcript;
    const rest = stripEcho(transcript, this.spoken);
    return from - this.from < ONSET_MS && split(rest).length <= FRAGMENT_WORDS ? '' : rest;
  }
}
