import type { ChatEntry, ChatTool, ToolKind } from '../types';
import type { Block } from './reduce';
import { agentSummary } from './progress';
import { isObj } from './limits';
import type { AcpToolCall } from './types';

const KINDS = new Map<string, ToolKind>([['read', 'read'], ['edit', 'edit'], ['delete', 'edit'], ['move', 'edit'], ['search', 'search'], ['execute', 'bash'], ['fetch', 'web']]);

function strOf(v: unknown): string | undefined {
  return typeof v === 'string' && v ? v : undefined;
}

export function commandOf(call: AcpToolCall): string | undefined {
  const raw = call.rawInput as { command?: unknown; cmd?: unknown } | null | undefined;
  const c = raw && typeof raw === 'object' ? (raw.command ?? raw.cmd) : undefined;
  if (Array.isArray(c)) return c.map((x) => (typeof x === 'string' ? quoted(x) : safeJson(x))).join(' ');
  return strOf(c);
}

const quoted = (s: string): string => (/^[\w@%+=:,./~-]+$/.test(s) ? s : `'${s.replaceAll("'", "'\\''")}'`);

export interface CallFile {
  path: string;
  diff?: { old: string; new: string };
}

export function filesOf(call: AcpToolCall): CallFile[] {
  const out: CallFile[] = [];
  const named = new Set<string>();
  for (const p of Array.isArray(call.content) ? call.content.filter(isObj) : []) {
    if (p.type !== 'diff') continue;
    const path = strOf(p.path) ?? '';
    named.add(path);
    out.push({ path, diff: { old: strOf(p.oldText) ?? '', new: strOf(p.newText) ?? '' } });
  }
  for (const l of Array.isArray(call.locations) ? call.locations : []) {
    const path = isObj(l) ? strOf(l.path) : undefined;
    if (!path || named.has(path)) continue;
    named.add(path);
    out.push({ path });
  }
  return out;
}

export function textOf(call: AcpToolCall): string {
  return (Array.isArray(call.content) ? call.content.filter(isObj) : [])
    .map((p) => {
      const c = (p as { content?: unknown }).content;
      return p.type === 'content' && isObj(c) && c.type === 'text' && typeof c.text === 'string' ? c.text : '';
    })
    .filter(Boolean)
    .join('\n');
}

export function toolOf(call: AcpToolCall): ChatTool {
  const kind: ToolKind = KINDS.get(strOf(call.kind) ?? '') ?? 'other';
  const files = filesOf(call);
  const first = files[0] as CallFile | undefined;
  const out = textOf(call);
  const raw = call.rawOutput;
  const rawText = !out && raw !== undefined && raw !== null ? (typeof raw === 'string' ? raw : safeJson(raw)) : '';
  return {
    name: strOf(call.kind) ?? 'tool',
    kind: first?.diff && kind === 'other' ? 'edit' : kind,
    label: strOf(call.title) ?? String(call.toolCallId ?? ''),
    path: first?.path || undefined,
    command: kind === 'bash' ? commandOf(call) : undefined,
    diff: first?.diff,
    more: files.length > 1 ? files.slice(1) : undefined,
    output: out || rawText || undefined,
    state: call.status === 'failed' ? 'failed' : call.status === 'completed' ? 'done' : 'running',
  };
}

export function safeJson(v: unknown): string {
  try {
    return JSON.stringify(v, null, 2) ?? '';
  } catch {
    return '';
  }
}

const withAgent = (tool: ChatTool, agent: ChatTool['agent'] | null): ChatTool => (agent ? { ...tool, kind: 'task', agent } : tool);

const cache = new WeakMap<Block, ChatEntry>();

export function entryOf(b: Block): ChatEntry | null {
  const hit = cache.get(b);
  if (hit) return hit;
  let e: ChatEntry | null = null;
  const base = { id: b.id, seq: b.seq, rev: 0, at: null as string | null };
  if (b.kind === 'user') e = { ...base, at: b.at ? new Date(b.at).toISOString() : null, kind: 'user', text: b.text };
  else if (b.kind === 'agent') e = { ...base, kind: 'assistant', text: b.text };
  else if (b.kind === 'tool') e = { ...base, kind: 'tool', tool: withAgent(toolOf(b.call), agentSummary(b)) };
  else if (b.kind === 'notice' || b.kind === 'error') e = { ...base, kind: 'notice', text: b.text };
  if (e) cache.set(b, e);
  return e;
}

export function settled(entry: ChatEntry, live: boolean): ChatEntry {
  const a = entry.tool?.agent;
  if (live || !entry.tool || !a || a.state !== 'running') return entry;
  return { ...entry, tool: { ...entry.tool, agent: { ...a, state: 'stopped' } } };
}
