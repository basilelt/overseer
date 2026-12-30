import { miniDiff, type MiniLine } from '../chat/tools';
import { commandOf, filesOf, safeJson, textOf } from './entries';
import { CALL_BUDGET, isObj, MAX_LOCATIONS, MAX_PARTS, MAX_STR, PART_TEXT } from './limits';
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
  const values = Object.values(v);
  return values.length >= 100 || values.some(trimmed);
}

// The conversation keeps shortened copies of large calls; a value at a limit may not be whole.
function shortened(content: AcpToolCall['content'], locations: AcpToolCall['locations'], raw: unknown): boolean {
  let total = 0;
  let long = (content?.length ?? 0) >= MAX_PARTS || (locations?.length ?? 0) >= MAX_LOCATIONS;
  for (const p of content ?? []) {
    const texts = p.type === 'diff' ? [p.oldText ?? '', p.newText] : p.type === 'content' ? [p.content.text ?? ''] : [];
    for (const x of texts) {
      total += x.length;
      if (x.length >= PART_TEXT) long = true;
    }
  }
  return long || total >= CALL_BUDGET || (raw !== undefined && trimmed(raw));
}

const some = <T>(v: T | undefined | null): T | undefined => (v === null || v === undefined || (Array.isArray(v) && !v.length) || (isObj(v) && !Object.keys(v).length) ? undefined : v);

export function askDetails(asked: AcpToolCall | undefined, known: AcpToolCall | undefined, title: string, plan = ''): AskDetails {
  const content = some(asked?.content);
  const locations = some(asked?.locations);
  const rawInput = some(asked?.rawInput);
  const call: AcpToolCall = { toolCallId: '', content: content ?? known?.content, locations: locations ?? known?.locations, rawInput: rawInput ?? known?.rawInput };
  const raw = isObj(call.rawInput) ? call.rawInput : {};
  const command = commandOf(call) ?? '';
  const cwdKey = ['cwd', 'workdir'].find((k) => typeof raw[k] === 'string');
  const cwd = cwdKey ? (raw[cwdKey] as string) : '';
  const changes = filesOf(call);
  const files = changes.map(({ path, diff }): AskFile => {
    const d = diff ? miniDiff(diff, Infinity) : null;
    return { path, added: d?.added ?? 0, removed: d?.removed ?? 0, runs: d ? runs(d.lines) : [] };
  });
  const text = plan ? '' : textOf(call);
  const shown = new Set<unknown>([command, cwd, text, plan, '', ...changes.flatMap((f) => [f.path, f.diff?.old, f.diff?.new])]);
  const named = raw.command !== undefined && raw.command !== null ? 'command' : 'cmd';
  const args = isObj(call.rawInput)
    ? Object.entries(raw)
        .filter(([k, v]) => v !== null && v !== undefined && !(command && k === named) && !shown.has(typeof v === 'string' && k === 'plan' ? v.trim() : v))
        .map(([k, v]) => `${k}: ${typeof v === 'string' ? v : safeJson(v)}`)
        .join('\n')
    : call.rawInput === undefined || call.rawInput === null
      ? ''
      : typeof call.rawInput === 'string'
        ? call.rawInput
        : safeJson(call.rawInput);
  const own = title.trim().replace(/^`+|`+$/g, '').trim();
  return {
    title: own === command.trim() || own === text.trim() ? '' : title,
    command,
    cwd,
    text,
    files,
    args,
    cut: shortened(content ? undefined : known?.content, locations ? undefined : known?.locations, rawInput ? undefined : known?.rawInput),
    empty: !command && !text && !plan && !files.length && !args,
  };
}
