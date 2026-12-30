import type { ChatEntry, ChatTool, ToolKind } from '../types';
import type { Block } from './reduce';
import { agentSummary } from './progress';
import { isObj } from './limits';
import type { AcpToolCall } from './types';

const KINDS = new Map<string, ToolKind>([['read', 'read'], ['edit', 'edit'], ['delete', 'edit'], ['move', 'edit'], ['search', 'search'], ['execute', 'bash'], ['fetch', 'web']]);

function strOf(v: unknown): string | undefined {
  return typeof v === 'string' && v ? v : undefined;
}

function commandOf(call: AcpToolCall): string | undefined {
  const raw = call.rawInput as { command?: unknown; cmd?: unknown } | null | undefined;
  const c = raw && typeof raw === 'object' ? (raw.command ?? raw.cmd) : undefined;
  if (Array.isArray(c)) return c.map((x) => (typeof x === 'string' ? x : '')).join(' ');
  return strOf(c);
}

export function toolOf(call: AcpToolCall): ChatTool {
  const kind: ToolKind = KINDS.get(strOf(call.kind) ?? '') ?? 'other';
  const parts = Array.isArray(call.content) ? call.content.filter(isObj) : [];
  const diff = parts.find((p) => p.type === 'diff') as Extract<NonNullable<AcpToolCall['content']>[number], { type: 'diff' }> | undefined;
  const out = parts
    .map((p) => {
      const c = (p as { content?: unknown }).content;
      return p.type === 'content' && isObj(c) && c.type === 'text' && typeof c.text === 'string' ? c.text : '';
    })
    .filter(Boolean)
    .join('\n');
  const raw = call.rawOutput;
  const rawText = !out && raw !== undefined && raw !== null ? (typeof raw === 'string' ? raw : safeJson(raw)) : '';
  const loc = Array.isArray(call.locations) && isObj(call.locations[0]) ? strOf(call.locations[0].path) : undefined;
  return {
    name: strOf(call.kind) ?? 'tool',
    kind: diff && kind === 'other' ? 'edit' : kind,
    label: strOf(call.title) ?? String(call.toolCallId ?? ''),
    path: (diff && strOf(diff.path)) || loc,
    command: kind === 'bash' ? commandOf(call) : undefined,
    diff: diff ? { old: strOf(diff.oldText) ?? '', new: typeof diff.newText === 'string' ? diff.newText : '' } : undefined,
    output: out || rawText || undefined,
    state: call.status === 'failed' ? 'failed' : call.status === 'completed' ? 'done' : 'running',
  };
}

function safeJson(v: unknown): string {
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
