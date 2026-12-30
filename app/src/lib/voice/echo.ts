export const ECHO_TAIL_MS = 400;
export const ONSET_MS = 1500;
export const BRIEF_MS = 450;
export const OPENING_MS = 600;
export const LEAD_MS = 150;
export const MAX_SPOKEN_WORDS = 200;

const REFUSAL = 'no dont never stop wait cancel hold undo skip non pas arrete arretez attends attendez annule nein nicht halt stopp warte abbrechen para espera cancela ferma aspetta annulla nao pare espere nee wacht nie hayir'.split(' ');

const INTERJECTION = new Set([
  ...REFUSAL,
  ...(
    'yes please okay ok yeah yep nope sure thanks now again go do continue right correct exactly ' +
    'oui daccord merci continue encore vasy vas stp ' +
    'ja doch weiter bitte genau danke mach los ' +
    'si vale claro sigue gracias adelante ' +
    'certo grazie vai sim obrigado tak evet'
  ).split(' '),
]);

const HALLUCINATION = [
  /i hope you enjoyed(?: this video)?/g,
  /thank you(?: very much| so much| for watching)?/g,
  /thanks(?: for watching)?/g,
  /(?:please )?(?:like and )?subscribe(?: to (?:my|the) channel)?/g,
  /(?:(?:i|we)(?:'ll| will) )?see you(?: guys| all)?(?: in the)? (?:next (?:time|video|one)|later|soon)/g,
  /bye/g,
  /the end/g,
  /merci d'avoir regardé(?: cette vidéo)?/g,
  /sous[ -]titrage(?: st'? ?\d+)?/g,
  /vielen dank fürs zuschauen/g,
  /gracias por ver(?: el v[ií]deo)?/g,
  /\byou\b/g,
];
export const silly = (text: string) => HALLUCINATION.reduce((t, re) => t.replace(re, ' '), text.toLowerCase().replace(/[^\p{L}\p{N}']+/gu, ' ')).trim() === '';

const SAID_LAST = new RegExp(`[\\s.,!?]+(?:${HALLUCINATION.map((re) => re.source).join('|')})[\\s.,!?]*$`, 'i');

/** Without what recognizers add to a silence: a politeness, "[BLANK_AUDIO]", "(music)". */
function plain(text: string): string {
  let t = text.replace(/\[[^\]]*\]|\([^)]*\)/g, ' ').trimEnd();
  for (let cut = t.replace(SAID_LAST, ''); cut !== t; cut = t.replace(SAID_LAST, '')) t = cut;
  return t;
}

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

/** How many of the words of `t` appear in `s`, in the same order. */
function inOrder(t: string[], s: string[]): number {
  let row = new Array<number>(s.length + 1).fill(0);
  for (const w of t) {
    const next = [0];
    for (let j = 0; j < s.length; j++) next.push(close(w, s[j]) ? row[j] + 1 : Math.max(row[j + 1], next[j]));
    row = next;
  }
  return row[s.length];
}

const FUNCTION = new Set('a an and are as at be can could do does for from had has have he i if in into is it its of on or our she should so that the their them then there these they this to want was we were what when which will with would you your'.split(' '));

const content = (keys: string[]) => keys.filter((k) => !INTERJECTION.has(k));

function opens(keys: string[], reply: string[]): boolean {
  const first = reply.slice(0, keys.length + 2);
  const hits = inOrder(keys, first);
  return hits >= 2 && hits >= keys.length * 0.6;
}

/** Whether it starts with a word people use to cut in or answer. */
export const cutsIn = (text: string) => INTERJECTION.has(norm(split(text)[0] ?? ''));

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

export interface Over {
  spoken: string;
  from: number;
  until: number;
  heard: Heard;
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
    // The reply stops as soon as a voice is detected, so a sound that goes on is not the reply.
    if (h.after > OPENING_MS || h.from + LEAD_MS < this.from) return false;
    const keys = split(text).map(norm);
    const reply = split(this.spoken).slice(0, MAX_SPOKEN_WORDS).map(norm);
    if (!keys.length) return false;
    const words = content(keys);
    if (h.from >= this.until) return h.after <= BRIEF_MS && !this.spoken.includes('?') && words.length >= 2 && near(keys, reply.slice(-keys.length - 1));
    const elapsed = (h.from - this.from) / 1000;
    const early = elapsed * 1000 < ONSET_MS;
    const around = reply.slice(Math.max(0, Math.floor(elapsed * 1.5) - 2), Math.ceil(elapsed * 4) + 3);
    if (REFUSAL.some((w) => keys.includes(w) && !around.some((r) => r === w || (soundsAs(w, r) && !keys.includes(r))))) return false;
    if (!silly(text) && adds(sounds(plain(text)), sounds(this.spoken).slice(0, MAX_SPOKEN_WORDS))) return false;
    if (early && keys.length <= 6 && opens(keys, reply)) return true;
    if (h.after > BRIEF_MS) return false;
    if (silly(text)) return true;
    if (early) return !INTERJECTION.has(keys[0]) || keys[0] === reply[0];
    if (keys.length > 4 && !this.spoken.includes('?') && followed(keys.slice(-3), reply) && inOrder(keys, reply) >= keys.length * 0.75) return true;
    if (!words.length || words.length < keys.length || keys.length > 4) return false;
    const echoed = keys.filter((k) => near([k], around));
    // An answer to a question may be a word of it: only a scrap without one is its echo.
    if (this.spoken.includes('?') && echoed.some((k) => !FUNCTION.has(k))) return false;
    return echoed.length * 2 >= keys.length;
  }

  /** What was playing when a sound was heard, to judge it once another reply plays. */
  over(heard: Heard): Over {
    return { spoken: this.spoken, from: this.from, until: this.until, heard };
  }

  static judge(o: Over, transcript: string): Judged {
    const then = new EchoGuard();
    [then.spoken, then.from, then.until] = [o.spoken, o.from, o.until];
    return then.judge(transcript, o.heard);
  }

  judge(transcript: string, h: Heard): Judged {
    const text = transcript.trim();
    if (!this.spoken || !text || h.from >= this.until + ECHO_TAIL_MS) return { text, ignored: '' };
    return this.echoes(text, h) ? { text: '', ignored: text } : { text, ignored: '' };
  }
}

const SOUNDS: [RegExp, string][] = [
  [/^(?:th|ph|[fv])/, 'f'],
  [/^(?:wr|[rwl])/, 'r'],
  [/^(?:kn|[mn])/, 'n'],
  [/^[aeiouhy]/, 'a'],
  [/^[pb]/, 'p'],
  [/^[td]/, 't'],
  [/^[ckqgj]/, 'k'],
  [/^[sz]/, 's'],
];
const onset = (w: string) => SOUNDS.find(([re]) => re.test(w))?.[1] ?? w[0];

const POINTER = ['it', 'this', 'that', 'them'];
const NUMBER = /^\d/;

const SYMBOL = new Set('dot point slash dash hyphen underscore percent pourcent prozent punkt punto'.split(' '));

/** Its words as they sound: "TypeScript" and "echo.ts" are two, "don't" is "do not". */
const sounds = (text: string) =>
  text
    .replace(/n['’]t\b/g, ' not')
    .replace(/(\p{Ll})(?=\p{Lu})|(\p{Lu})(?=\p{Lu}\p{Ll})/gu, '$& ')
    .replace(/%/g, ' percent')
    .split(/[\s./_\\-]+/)
    .map(norm)
    .filter(Boolean);

/** How many heard words the next words of the reply cover, and how many of those: a recognizer splits and joins words. */
function covers(keys: string[], next: string[]): [number, number] | null {
  for (let j = 0; j < next.length; j++) if (close(keys[0], next[j])) return [1, j + 1];
  for (let j = 0; j < next.length; j++) {
    for (let n = 2; n <= Math.min(3, keys.length); n++) if (close(keys.slice(0, n).join(''), next[j])) return [n, j + 1];
    if (close(keys[0], next[j] + next[j + 1])) return [1, j + 2];
    if (keys.length === 1 && next[j].startsWith(keys[0])) return [1, j + 1];
  }
  return null;
}

function misheard(k: string, next: string): boolean {
  const same = onset(k) === onset(next);
  if (INTERJECTION.has(k)) return k[0] === next[0] || (same && onset(k) !== 'a');
  // A number is written in digits or in words, whatever was said.
  return same || NUMBER.test(k) || NUMBER.test(next);
}

/** Whether a word follows words of the reply and is not the next one misheard: those keep how they start. */
function adds(keys: string[], reply: string[]): boolean {
  let best = 0;
  let found = false;
  for (let i = 0; i < reply.length; i++) {
    let at = i;
    let hits = 0;
    let own = false;
    for (let n = 0; n < keys.length; n++) {
      const k = keys[n];
      const next = reply.slice(at, at + 3);
      const c = hits ? covers(keys.slice(n), next) : close(k, reply[i]) ? [1, 1] : null;
      if (c) {
        n += c[0] - 1;
        at += c[1];
        hits++;
      } else if (REFUSAL.includes(k) || SYMBOL.has(k)) continue;
      else if (!hits || !next.length) own ||= hits > 1;
      else if (!FUNCTION.has(k) && POINTER.includes(keys[n + 1]) && !reply.slice(at, at + 6).includes(keys[n + 1])) own = true;
      else own ||= (hits > 1 || INTERJECTION.has(k)) && !FUNCTION.has(k) && !misheard(k, next[0]);
    }
    if (hits > best || (hits === best && !own)) found = own;
    best = Math.max(best, hits);
  }
  return found;
}

/** Whether a cut or misheard `r` can come out as `w`, as "stopped" does as "stop". */
const soundsAs = (w: string, r: string) => r.startsWith(w) || (r.length > 3 && w.startsWith(r)) || (w === 'no' && r === 'know') || (w === 'dont' && r === 'not');

const followed = (keys: string[], reply: string[]) => reply.some((_, i) => keys.every((k, j) => i + j < reply.length && close(k, reply[i + j])));

const near = (keys: string[], reply: string[]) => keys.every((k) => reply.some((r) => close(k, r)));
