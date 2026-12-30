import { miniDiff, type MiniLine } from '../chat/tools';
import { visible } from '../chat/visible';
import { commandOf, filesOf, safeJson, textOf, type CallFile } from './entries';
import { CALL_BUDGET, isObj, MAX_KEY, MAX_LOCATIONS, MAX_PARTS, MAX_PATH, MAX_STR, PART_TEXT } from './limits';
import type { AcpToolCall } from './types';

export interface AskRun {
  kind: MiniLine['kind'];
  text: string;
}

export interface AskFile {
  path: string;
  added: number;
  removed: number;
  runs: AskRun[];
}

export interface AskDetails {
  title: string;
  command: string;
  cwd: string;
  text: string;
  files: AskFile[];
  args: string;
  cut: boolean;
  empty: boolean;
}

const SIGN = { add: '+ ', del: '- ', ctx: '  ' };

function runs(lines: MiniLine[]): AskRun[] {
  const out: { kind: MiniLine['kind']; lines: string[] }[] = [];
  for (const l of lines) {
    const last = out[out.length - 1];
    if (last?.kind === l.kind) last.lines.push(SIGN[l.kind] + l.text);
    else out.push({ kind: l.kind, lines: [SIGN[l.kind] + l.text] });
  }
  return out.map((r) => ({ kind: r.kind, text: r.lines.join('\n') }));
}

function trimmed(v: unknown): boolean {
  if (v === undefined) return true;
  if (typeof v === 'string') return v.length >= MAX_STR;
  if (Array.isArray(v)) return v.length >= 200 || v.some(trimmed);
  if (!isObj(v)) return false;
  const entries = Object.entries(v);
  return entries.length >= 100 || entries.some(([k, x]) => k.length >= MAX_KEY || trimmed(x));
}

// The conversation keeps shortened copies of large calls; a value at a limit may not be whole.
function shortened(content: AcpToolCall['content'], locations: AcpToolCall['locations'], raw: unknown): boolean {
  let total = 0;
  let long = (content?.length ?? 0) >= MAX_PARTS || (locations?.length ?? 0) >= MAX_LOCATIONS || !!locations?.some((l) => l.path.length >= MAX_PATH);
  for (const p of content ?? []) {
    if (p.type === 'other' || (p.type === 'content' && p.content.type !== 'text') || (p.type === 'diff' && p.path.length >= MAX_PATH)) long = true;
    const texts = p.type === 'diff' ? [p.oldText ?? '', p.newText] : p.type === 'content' ? [p.content.text ?? ''] : [];
    for (const x of texts) {
      total += x.length;
      if (x.length >= PART_TEXT) long = true;
    }
  }
  return long || total >= CALL_BUDGET || (raw !== undefined && trimmed(raw));
}

const some = <T>(v: T | undefined | null): T | undefined => (v === null || v === undefined || (Array.isArray(v) && !v.length) || (isObj(v) && !Object.keys(v).length) ? undefined : v);
const list = (v: unknown): unknown[] => (Array.isArray(v) ? v : v === undefined || v === null ? [] : [v]);
const optional = (v: unknown): boolean => v === undefined || v === null || typeof v === 'string';

function readable(p: unknown): boolean {
  if (!isObj(p)) return false;
  if (p.type === 'diff') return typeof p.path === 'string' && !!p.path && optional(p.oldText) && optional(p.newText) && !!(p.oldText || p.newText);
  return p.type === 'content' && isObj(p.content) && p.content.type === 'text' && typeof p.content.text === 'string';
}

const located = (l: unknown): boolean => isObj(l) && typeof l.path === 'string' && !!l.path;

function partJson(v: unknown): string {
  // Images and attachments travel as base64, which nobody can read.
  const short = (x: unknown): unknown => (isObj(x) ? Object.fromEntries(Object.entries(x).map(([k, y]) => [k, (k === 'data' || k === 'blob') && typeof y === 'string' && y.length > 200 ? `(${y.length} characters)` : short(y)])) : x);
  return safeJson(short(v));
}

const PATHS = new Set(['path', 'file', 'file_path', 'filePath', 'filepath', 'filename', 'abs_path', 'absolute_path', 'target_file', 'uri']);
const OLD = new Set(['old_string', 'oldString', 'old_str', 'old_text', 'oldText']);
const NEW = new Set(['new_string', 'newString', 'new_str', 'new_text', 'newText', 'content', 'contents', 'file_text']);
const SAID = new Set(['description', 'message', 'text', 'content', 'prompt', 'reason', 'plan']);

function untick(s: string): string {
  let a = 0;
  let b = s.length;
  while (a < b && s[a] === '`') a++;
  while (b > a && s[b - 1] === '`') b--;
  return s.slice(a, b).trim();
}

function fileOf({ path, diff }: CallFile): AskFile {
  if (!diff) return { path: visible(path), added: 0, removed: 0, runs: [] };
  const d = miniDiff(diff, Infinity, true)!;
  const out = runs(d.lines);
  if (diff.old && diff.new && diff.old.endsWith('\n') !== diff.new.endsWith('\n')) out.push({ kind: diff.old.endsWith('\n') ? 'add' : 'del', text: '\\ No newline at end of file' });
  return { path: visible(path), added: d.added, removed: d.removed, runs: out.map((r) => ({ kind: r.kind, text: visible(r.text) })) };
}

export function askDetails(asked: AcpToolCall | undefined, known: AcpToolCall | undefined, title: string, plan = ''): AskDetails {
  const parts = list(asked?.content);
  const places = list(asked?.locations);
  const odd = [...parts.filter((p) => !readable(p)), ...places.filter((l) => !located(l))];
  const content = some(parts.filter(readable) as NonNullable<AcpToolCall['content']>);
  const locations = some(places.filter(located) as NonNullable<AcpToolCall['locations']>);
  const rawInput = some(asked?.rawInput);
  const call: AcpToolCall = { toolCallId: '', content: content ?? known?.content, locations: locations ?? known?.locations, rawInput: rawInput ?? known?.rawInput };
  const raw = isObj(call.rawInput) ? call.rawInput : {};
  const command = commandOf(call) ?? '';
  const cwdKey = ['cwd', 'workdir'].find((k) => typeof raw[k] === 'string' && raw[k]);
  const cwd = cwdKey ? (raw[cwdKey] as string) : '';
  const files = filesOf(call);
  const text = plan ? '' : textOf(call);
  const named = raw.command !== undefined && raw.command !== null ? 'command' : 'cmd';
  const target = Object.entries(raw).find(([k, v]) => PATHS.has(k) && typeof v === 'string')?.[1];
  const edited = target === undefined || files.length === 1 ? files : files.filter((f) => f.path === target);
  const shown = (k: string, v: unknown): boolean => {
    if (v === null || v === undefined || k === cwdKey || (command && k === named)) return true;
    if (typeof v !== 'string') return false;
    if (SAID.has(k) && v.trim() && (v.trim() === text.trim() || v.trim() === plan || v === command)) return true;
    if (PATHS.has(k)) return files.some((f) => f.path === v);
    return (OLD.has(k) && edited.some((f) => f.diff?.old === v)) || (NEW.has(k) && edited.some((f) => f.diff?.new === v));
  };
  const args: string[] = [];
  const kind = asked?.kind ?? known?.kind;
  if (!command && (kind === 'delete' || kind === 'move')) args.push(`kind: ${kind}`);
  if (isObj(call.rawInput)) for (const [k, v] of Object.entries(raw)) if (!shown(k, v)) args.push(`${k}: ${typeof v === 'string' && v ? v : safeJson(v)}`);
  if (!isObj(call.rawInput) && call.rawInput !== undefined && call.rawInput !== null) args.push(typeof call.rawInput === 'string' ? call.rawInput : safeJson(call.rawInput));
  for (const p of odd) args.push(partJson(p));
  const own = untick(title.trim());
  return {
    title: own === command.trim() || own === text.trim() ? '' : visible(title),
    command: visible(command),
    cwd: visible(cwd),
    text: visible(text),
    files: files.map(fileOf),
    args: visible(args.join('\n')),
    cut: shortened(content ? undefined : known?.content, locations ? undefined : known?.locations, rawInput ? undefined : known?.rawInput),
    empty: !command && !cwd && !text && !plan && !files.length && !args.length,
  };
}
