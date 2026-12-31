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
    'ja doch weiter bitte genau danke mach ' +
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
    if (answers(keys, reply)) return false;
    if (early && keys.length <= 6 && opens(keys, reply)) return true;
    if (h.after > BRIEF_MS) return false;
    if (silly(text)) return true;
    if (early) return !INTERJECTION.has(keys[0]) || keys[0] === reply[0];
    // Word for word what was just played: "you can go ahead" is no approval then.
    const said = keys.length >= 3 && (!this.spoken.includes('?') || keys.some((k) => SPEAKER.includes(k)));
    if (said && followed(keys, reply.slice(Math.max(0, Math.floor(elapsed * 1.5) - 2), Math.ceil(elapsed * 4) + keys.length))) return true;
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

/** Who asks, in a question of the reply; its answer rarely repeats them. */
const SPEAKER = ['i', 'you', 'we'];

const POLITE = 'please thanks stp merci bitte danke gracias grazie obrigado tak'.split(' ');
const COMMAND = new Set(
  (
    'merge approve accept reject ignore revert undo redo rename remove delete drop close reopen open ship push commit deploy release publish ' +
    'run rerun retry try test check review fix change update add put use keep leave make start restart rebase squash explain show send save do ' +
    'fusionne valide accepte refuse ignore annule renomme supprime enleve ferme ouvre pousse deploie publie lance relance teste corrige garde montre envoie fais'
  ).split(' '),
);
const POINTER = 'it this that them ca cela'.split(' ');

const first = (w: string) => w.replace(/^wr/, 'r')[0];

const MAX_ANSWER_WORDS = 40;

/** Whether an answer or an order ("merge it") comes right after words of the reply. Any other new word may be the reply misheard. */
function answers(keys: string[], reply: string[]): boolean {
  if (keys.length > MAX_ANSWER_WORDS) return false;
  let best = 0;
  let found = false;
  for (let i = 0; i < reply.length; i++) {
    let at = i;
    let hits = 0;
    let solid = false;
    let after = false;
    let own = false;
    for (let n = 0; n < keys.length; n++) {
      const k = keys[n];
      const next = reply.slice(at, hits ? at + 3 : at + 1);
      const j = next.findIndex((r) => close(k, r));
      if (j >= 0) {
        at += j + 1;
        hits++;
        // "Yes", "okay" and small words are heard in anything.
        solid ||= !INTERJECTION.has(k) && !FUNCTION.has(k);
        after = true;
        continue;
      }
      if (!solid) continue;
      if (INTERJECTION.has(k)) own ||= after && k !== keys[n - 1] && !FUNCTION.has(k) && !REFUSAL.includes(k) && !POLITE.includes(k) && !(next[0] && first(k) === first(next[0])) && !(k.length > 3 && next.some((r) => r.includes(k)));
      else if (n === keys.length - 2 && COMMAND.has(k) && POINTER.includes(keys[n + 1]) && !reply.slice(at, at + 6).includes(keys[n + 1])) own = true;
      after = false;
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
