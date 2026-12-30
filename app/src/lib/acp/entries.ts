import type { ChatEntry, ChatTool, ToolKind } from '../types';
import type { Block } from './reduce';
import { agentSummary } from './progress';
import type { AcpToolCall } from './types';

const KINDS: Record<string, ToolKind> = { read: 'read', edit: 'edit', delete: 'edit', move: 'edit', search: 'search', execute: 'bash', fetch: 'web' };

function strOf(v: unknown): string | undefined {
  return typeof v === 'string' && v ? v : undefined;
}

function commandOf(call: AcpToolCall): string | undefined {
  const raw = call.rawInput as { command?: unknown; cmd?: unknown } | null | undefined;
  const c = raw && typeof raw === 'object' ? (raw.command ?? raw.cmd) : undefined;
  if (Array.isArray(c)) return c.map(String).join(' ');
  return strOf(c);
}

export function toolOf(call: AcpToolCall): ChatTool {
  const kind: ToolKind = KINDS[call.kind ?? ''] ?? 'other';
  const parts = call.content ?? [];
  const diff = parts.find((p) => p.type === 'diff') as Extract<NonNullable<AcpToolCall['content']>[number], { type: 'diff' }> | undefined;
  const out = parts
    .map((p) => (p.type === 'content' && p.content?.type === 'text' ? (p.content.text ?? '') : ''))
    .filter(Boolean)
    .join('\n');
  const raw = call.rawOutput;
  const rawText = !out && raw !== undefined && raw !== null ? (typeof raw === 'string' ? raw : JSON.stringify(raw, null, 2)) : '';
  const title = call.title ?? call.toolCallId;
  return {
    name: call.kind ?? 'tool',
    kind: diff && kind === 'other' ? 'edit' : kind,
    label: title,
    path: diff?.path ?? call.locations?.[0]?.path,
    command: kind === 'bash' ? commandOf(call) : undefined,
    diff: diff ? { old: diff.oldText ?? '', new: diff.newText } : undefined,
    output: out || rawText || undefined,
    state: call.status === 'failed' ? 'failed' : call.status === 'completed' ? 'done' : 'running',
  };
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
