import type { ChatEntry } from '../types';
import { visible } from './visible';

export interface PromptOption {
  label: string;
  keys: string[];
  description?: string;
  input?: boolean;
  chat?: boolean;
  checked?: boolean;
}

export interface PromptTab {
  label: string;
  done: boolean;
  current: boolean;
}

export interface PromptCard {
  question: string;
  options: PromptOption[];
  cut?: boolean;
  open?: boolean;
  tabs?: PromptTab[];
  submit?: PromptOption;
  cancel?: boolean;
}

const BOX = /^\s*[│┃╭╮╰╯▌]|[\s│┃╭╮╰╯▌]+$/g;
const MARK = /^[❯›>▶●◉]\s*/;
const NUMBERED = /^(?:[❯›>▶●◉]\s*)?(\d{1,2})[.)]\s+(.+)$/;
const SHORTCUT = /\s*\((y|n|a|p|esc|enter)\)\s*$/i;
const RULE = /^[─━═╌\-\s]+$/;
const TABS = /^ {0,2}←.*[☐□◻☒■◼✔✓].*→\s*$/;
const TAB = /([☐□◻☒■◼✔✓])\s+(.+?)(?=\s+[☐□◻☒■◼✔✓]\s|\s*→|$)/g;
const EDGE = /^[─━═]{8,}\s*$/;
const TURN = /^[•●⏺✻✽✢›❯]\s/;
const REVIEW = /^ {0,2}Review your answers\s*$/;
const PRINTS_TURNS = new Set(['claude', 'codex']);
const LIVE = /^\s*[⠀-⣿✻✽✢✶✳◐◓◑◒]\s/;
const HEADER = /^\s*[☐□◻☒■◼]\s/;
const OPENER = /^ {0,2}(Would you like|Do you want|Allow) /;
const CHECK = /^\[([ ✔✓x×])\]\s*/;
const SUBMIT = /^(?:[❯›>▶]\s*)?(Submit|Next)$/;
const TYPE = /^Type something\.?$/;

function clean(l: string): string {
  return l.replace(BOX, '');
}

function shortcut(label: string): string | null {
  const m = label.match(SHORTCUT);
  return m ? m[1].toLowerCase() : null;
}

function label(text: string): string {
  return visible(text.replace(SHORTCUT, '').trim());
}

type Above = Pick<PromptCard, 'question' | 'cut' | 'open'>;
type Reader = (first: number, form?: boolean) => Above;

function dedent(lines: string[]): string {
  const text = lines.filter((l) => !/^\s*[─━═╌]+\s*$/.test(l));
  const pad = Math.min(...text.filter((l) => l.trim()).map((l) => l.search(/\S/)));
  return visible(text.map((l) => l.slice(pad).trimEnd()).join('\n')).replace(/\n{3,}/g, '\n\n').trim();
}

function reader(lines: string[], from: number, agent: string, rows: number): Reader {
  const turns = PRINTS_TURNS.has(agent);
  return (first, form = false) => {
    const end = from + first;
    let i = end - 1;
    while (i >= 0 && !lines[i].trim()) i--;
    const last = i;
    while (i >= 0 && !EDGE.test(lines[i]) && !(form && TABS.test(lines[i])) && !(turns && i < last && TURN.test(lines[i])) && !(form && HEADER.test(lines[i]))) i--;
    let top = i + 1;
    let bounded = i >= 0;
    const full = rows > 0 && lines.length >= rows - 6;
    if (agent === 'codex') {
      const opener = lines.findIndex((l, j) => j >= top && j < end && OPENER.test(l) && (j === 0 || !lines[j - 1].trim()));
      if (opener >= 0) {
        top = opener;
        bounded ||= opener > 0 || !full;
      }
    }
    const out: Above = { question: dedent(lines.slice(top, end)) };
    if (!bounded) {
      out.open = true;
      if (full) out.cut = true;
    }
    return out;
  };
}

function moves(from: number, to: number): string[] {
  return Array(Math.abs(to - from)).fill(to > from ? 'down' : 'up');
}

function arrows(from: number, to: number): string[] {
  return [...moves(from, to), 'enter'];
}

function above(lines: string[], first: number, re: RegExp): number {
  for (let i = first - 1; i >= 0; i--) if (re.test(lines[i])) return i;
  return -1;
}

// The tab line opens a question: only a rule or the agent's last words stand right above it.
function tabLine(lines: string[], first: number): number {
  const at = above(lines, first, TABS);
  if (at < 0) return -1;
  let i = at - 1;
  while (i >= 0 && !lines[i].trim()) i--;
  return i < 0 || EDGE.test(lines[i]) || TURN.test(lines[i]) ? at : -1;
}

function tabs(line: string, review: boolean): PromptTab[] | undefined {
  const out = [...line.replace(/[←→]/g, '').matchAll(TAB)].map((m) => ({ label: m[2].trim(), done: m[1] === '☒' || m[1] === '■' || m[1] === '◼', current: false }));
  if (!out.length) return undefined;
  const now = review ? out.length - 1 : out.findIndex((t, i) => !t.done && i < out.length - 1);
  if (now >= 0) out[now].current = true;
  return out;
}

function details(lines: string[], from: number, to: number): string | undefined {
  const out: string[] = [];
  for (let i = from + 1; i < to; i++) {
    const t = lines[i].trim();
    if (!t || RULE.test(t) || SUBMIT.test(t) || !/^\s{2,}/.test(lines[i])) break;
    out.push(t);
  }
  return out.length ? visible(out.join(' ')) : undefined;
}

function wrapped(lines: string[], from: number, to: number): string {
  const col = lines[from].match(/^\s*(?:[❯›>▶●◉]\s*)?\d{1,2}[.)]\s+/)?.[0].length ?? 0;
  const out: string[] = [];
  for (let i = from + 1; i < to && lines[i].trim() && lines[i].search(/\S/) >= col && !RULE.test(lines[i].trim()); i++) out.push(lines[i].trim());
  return out.map((l) => ` ${l}`).join('');
}

function numbered(lines: string[], agent: string, read: Reader): PromptCard | null {
  const hits: { i: number; n: number; text: string; cursor: boolean }[] = [];
  lines.forEach((l, i) => {
    const t = l.trim();
    const m = t.match(NUMBERED);
    if (m) hits.push({ i, n: Number(m[1]), text: m[2].trim(), cursor: MARK.test(t) });
  });
  if (!hits.length) return null;
  let end = hits.length - 1;
  let start = end;
  while (start > 0 && hits[start - 1].n === hits[start].n - 1 && hits[start].i - hits[start - 1].i <= 6) start--;
  const group = hits.slice(start, end + 1);
  if (group[0].n !== 1 || group.length < 2) return null;
  const last = group[group.length - 1];
  const chat = group.length > 2 && (/^Chat about this$/.test(last.text.replace(MARK, '')) || lines.slice(group[group.length - 2].i + 1, last.i).some((l) => l.trim() && RULE.test(l.trim()))) ? last : null;
  const multi = group.some((g) => CHECK.test(g.text));
  const body = chat ? group[group.length - 2] : last;
  let submitAt = -1;
  for (let i = body.i + 1; i < Math.min(chat ? chat.i : lines.length, body.i + 8); i++) {
    if (SUBMIT.test(lines[i].trim())) {
      submitAt = i;
      break;
    }
  }
  const field = chat ? group[group.length - 2] : multi ? last : group.find((g) => TYPE.test(g.text.replace(CHECK, '').replace(MARK, '')));
  const strip = tabLine(lines, group[0].i);
  const reviewed = strip < 0 ? -1 : lines.findIndex((l, i) => i > strip && l.trim() && !RULE.test(l.trim()));
  const review = reviewed >= 0 && reviewed < group[0].i && REVIEW.test(lines[reviewed]) ? reviewed : -1;
  const head = strip < 0 ? undefined : tabs(lines[strip], review >= 0);
  const ask = !!(chat || field || head || submitAt >= 0);
  const at = group.find((g) => g.cursor);
  const submitN = body.n + 1;
  const pos = (g: (typeof group)[number]) => (g === chat && submitAt >= 0 ? g.n + 1 : g.n);
  const cursor = at ? pos(at) : submitAt >= 0 && MARK.test(lines[submitAt].trim()) ? submitN : group[0].n;
  const cursorIdx = Math.max(0, group.findIndex((g) => g.cursor));
  const options = group.map((g, j) => {
    const next = j + 1 < group.length ? group[j + 1].i : submitAt >= 0 ? submitAt : lines.length;
    const whole = ask ? g.text : g.text + wrapped(lines, g.i, next);
    const box = whole.match(CHECK);
    const text = whole.replace(CHECK, '');
    const o: PromptOption = { label: `${g.n}. ${label(text)}`, keys: [] };
    const sc = shortcut(whole);
    if (ask) {
      o.keys = g === field ? moves(cursor, g.n) : g === chat ? arrows(cursor, pos(g)) : multi ? [...moves(cursor, g.n), 'space'] : arrows(cursor, g.n);
      const d = details(lines, g.i, next);
      if (d) o.description = d;
      if (g === field) o.input = true;
      if (g === chat) o.chat = true;
      if (box) o.checked = box[1] !== ' ';
    } else o.keys = agent === 'codex' && sc ? [sc] : agent === 'codex' && !sc ? arrows(cursorIdx, j) : [String(g.n)];
    return o;
  });
  const top: Above = review >= 0 ? { question: lines.slice(review, group[0].i).map((l) => l.trim()).filter((t) => t && !RULE.test(t)).map(visible).join('\n') } : read(group[0].i, ask);
  const card: PromptCard = { ...top, options };
  if (head) card.tabs = head;
  if (submitAt >= 0) card.submit = { label: lines[submitAt].trim().match(SUBMIT)![1], keys: arrows(cursor, submitN) };
  if (ask && lines.slice(last.i).some((l) => /esc to cancel/i.test(l))) card.cancel = true;
  return card;
}

function cursorMenu(lines: string[], read: Reader): PromptCard | null {
  for (let i = lines.length - 1; i >= 0; i--) {
    const raw = lines[i];
    const m = raw.match(/^(\s*)([❯›▶])\s+(\S.*)$/);
    if (!m) continue;
    const col = raw.length - m[3].length;
    const sibling = (l: string | undefined) => l !== undefined && l.trim() !== '' && l.length > col && !l.slice(0, col).trim() && l[col] !== ' ';
    let a = i;
    let b = i;
    while (sibling(lines[a - 1])) a--;
    while (sibling(lines[b + 1])) b++;
    if (a === b) return null;
    const options = lines.slice(a, b + 1).map((l, j) => ({ label: label(j + a === i ? m[3] : l.trim()), keys: arrows(i - a, j) }));
    return { ...read(a), options };
  }
  return null;
}

function letters(lines: string[], read: Reader): PromptCard | null {
  const opts: { i: number; label: string; key: string }[] = [];
  lines.forEach((l, i) => {
    const t = l.trim().replace(MARK, '');
    const sc = shortcut(t);
    if (sc && t.length < 120) opts.push({ i, label: label(t), key: sc });
  });
  if (opts.length < 2) return null;
  const last = opts.filter((o) => o.i >= opts[opts.length - 1].i - 6);
  if (last.length < 2) return null;
  return { ...read(last[0].i), options: last.map((o) => ({ label: o.label, keys: [o.key] })) };
}

function yesNo(lines: string[], read: Reader): PromptCard | null {
  for (let i = lines.length - 1; i >= Math.max(0, lines.length - 4); i--) {
    const t = lines[i].trim();
    if (!t) continue;
    if (/[[(]\s*y(es)?\s*\/\s*n(o)?\s*[\])]/i.test(t))
      return {
        ...read(i + 1),
        options: [
          { label: 'Yes', keys: ['y', 'enter'] },
          { label: 'No', keys: ['n', 'enter'] },
        ],
      };
    return null;
  }
  return null;
}

export function parsePrompt(screen: string, agent: string, rows = 0): PromptCard | null {
  const lines = screen.replace(/\r/g, '').split('\n').map(clean);
  while (lines.length && !lines[lines.length - 1].trim()) lines.pop();
  const from = Math.max(0, lines.length - 40);
  const tail = lines.slice(from);
  const read = reader(lines, from, agent, rows);
  return numbered(tail, agent, read) ?? letters(tail, read) ?? cursorMenu(tail, read) ?? yesNo(tail, read);
}

const COUNTER = /\d+(?:\.\d+)?(?=\s*(?:ms|s|m|h|k?\s*tokens)\b)/g;

/** What the card shows, without the counters of a running line above the paragraph that asks. */
export function cardKey(card: PromptCard | null): string {
  if (!card) return '';
  const lines = card.question.split('\n');
  const asked = lines.map((l) => !l.trim()).lastIndexOf(true);
  if (!card.open || asked < 0) return JSON.stringify(card);
  const question = lines.map((l, i) => (i < asked && LIVE.test(l) ? l.replace(LIVE, '').replace(COUNTER, '0') : l)).join('\n');
  return JSON.stringify({ ...card, question });
}

export const PICKER_PROBES_MS = [400, 800, 1300];

export function isPickerCommand(text: string): boolean {
  return /^\/[\w:.-]+$/.test(text.trim());
}

export function parsePicker(screen: string, agent: string, rows = 0): PromptCard | null {
  const tail = screen.replace(/\r/g, '').split('\n').filter((l) => l.trim()).slice(-3).join('\n');
  return /esc to (cancel|go back|close|exit)/i.test(tail) ? parsePrompt(screen, agent, rows) : null;
}

// The daemon cuts tool commands at 8 KiB on a character boundary without saying so.
const DAEMON_CAP = (8 << 10) - 3;

export function pendingCommand(entries: ChatEntry[]): string {
  let found = '';
  for (let i = entries.length - 1; i >= 0 && entries[i].kind === 'tool'; i--) {
    const tool = entries[i].tool;
    if (tool?.state !== 'running') continue;
    if (found || !tool.command || tool.truncated || new TextEncoder().encode(tool.command).length >= DAEMON_CAP) return '';
    found = tool.command;
  }
  return found;
}
