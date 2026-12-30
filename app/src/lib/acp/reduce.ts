import type { AcpCommand, AcpEvent, AcpPlanEntry, AcpToolCall, PermissionOption } from './types';

export type Block =
  | { id: string; seq: number; kind: 'user'; text: string; at?: number }
  | { id: string; seq: number; kind: 'agent'; text: string }
  | { id: string; seq: number; kind: 'thought'; text: string }
  | { id: string; seq: number; kind: 'tool'; call: AcpToolCall; at?: number; endAt?: number }
  | { id: string; seq: number; kind: 'permission'; reqId: string; toolCall?: AcpToolCall; options: PermissionOption[]; outcome?: Outcome }
  | { id: string; seq: number; kind: 'notice'; text: string }
  | { id: string; seq: number; kind: 'error'; text: string }
  | { id: string; seq: number; kind: 'end'; stopReason: string; error?: string };

export type Outcome = { outcome: 'selected'; optionId: string } | { outcome: 'cancelled' };

export interface Usage {
  used: number;
  size: number;
}

export interface AcpView {
  blocks: Block[];
  cursor: number;
  plan: AcpPlanEntry[] | null;
  mode: string | null;
  commands: AcpCommand[] | null;
  title: string | null;
  usage: Usage | null;
  busy: boolean;
  turn: number;
  tools: Map<string, number>;
  asks: Map<string, number>;
  prompted: boolean;
}

export const EMPTY_VIEW: AcpView = {
  blocks: [],
  cursor: 0,
  plan: null,
  mode: null,
  commands: null,
  title: null,
  usage: null,
  busy: false,
  turn: 0,
  tools: new Map(),
  asks: new Map(),
  prompted: false,
};

export interface Stats {
  writes: number;
}

type Update = NonNullable<AcpEvent['update']>;

const text = (c: unknown): string => {
  const o = c as { type?: string; text?: string } | null | undefined;
  return o && o.type === 'text' && typeof o.text === 'string' ? o.text : '';
};

const closed = (c: AcpToolCall): boolean => c.status === 'completed' || c.status === 'failed';

const STATUS = new Set(['pending', 'in_progress', 'completed']);

function todosPlan(todos: unknown[]): AcpPlanEntry[] {
  const out: AcpPlanEntry[] = [];
  for (const t of todos) {
    const o = t as { content?: unknown; status?: unknown; priority?: unknown } | null;
    if (!o || typeof o.content !== 'string') continue;
    const e: AcpPlanEntry = { content: o.content, status: STATUS.has(o.status as string) ? (o.status as AcpPlanEntry['status']) : 'pending' };
    if (o.priority === 'high' || o.priority === 'medium' || o.priority === 'low') e.priority = o.priority;
    out.push(e);
  }
  return out;
}

function mergeCall(base: AcpToolCall | undefined, u: Partial<AcpToolCall> & { toolCallId: string }): AcpToolCall {
  const out: AcpToolCall = { ...(base ?? {}), toolCallId: u.toolCallId };
  for (const k of ['title', 'kind', 'status', 'content', 'locations', 'rawInput', 'rawOutput'] as const) {
    const v = u[k];
    if (v !== undefined && v !== null) (out as unknown as Record<string, unknown>)[k] = v;
  }
  return out;
}

function abandon(v: AcpView, edit: (i: number, f: (b: Block) => Block) => void, at: number | undefined, status = 'failed') {
  for (let i = v.blocks.length - 1; i >= 0; i--) {
    const b = v.blocks[i];
    if (b.kind === 'user') return;
    if (b.kind !== 'tool' || closed(b.call)) continue;
    edit(i, (x) => {
      const t = x as Extract<Block, { kind: 'tool' }>;
      t.call = { ...t.call, status };
      t.endAt = at;
      return x;
    });
  }
}

export function reduce(prev: AcpView, events: AcpEvent[], stats?: Stats): AcpView {
  if (!events.length) return prev;
  const v: AcpView = { ...prev, blocks: prev.blocks.slice(), tools: new Map(prev.tools), asks: new Map(prev.asks) };
  const fresh = new Set<Block>();
  const write = (b: Block) => {
    if (stats) stats.writes++;
    return b;
  };
  const push = (b: Block) => {
    v.blocks.push(write(b));
    fresh.add(b);
    return b;
  };
  const edit = (i: number, f: (b: Block) => Block) => {
    const old = v.blocks[i];
    if (fresh.has(old)) {
      write(old);
      f(old);
      return;
    }
    const next = f({ ...old } as Block);
    v.blocks[i] = write(next);
    fresh.add(next);
  };
  const last = () => v.blocks[v.blocks.length - 1];

  for (const e of events) {
    if (e.seq <= v.cursor) continue;
    v.cursor = e.seq;
    switch (e.t) {
      case 'prompt': {
        v.busy = true;
        v.prompted = true;
        if (typeof e.turn === 'number') v.turn = e.turn;
        const t = (e.content ?? []).map((c) => text(c) || (c.type === 'resource_link' || c.type === 'image' ? `[${c.type}]` : '')).filter(Boolean).join('\n');
        push({ id: `user-${e.seq}`, seq: e.seq, kind: 'user', text: t, at: e.at });
        break;
      }
      case 'turn_end': {
        v.busy = false;
        v.prompted = false;
        abandon(v, edit, e.at, e.stopReason === 'end_turn' && !e.error ? 'completed' : 'failed');
        if (typeof e.turn === 'number') v.turn = e.turn;
        if (e.stopReason && (e.stopReason !== 'end_turn' || e.error)) push({ id: `end-${e.seq}`, seq: e.seq, kind: 'end', stopReason: e.stopReason, error: e.error });
        break;
      }
      case 'notice':
        push({ id: `notice-${e.seq}`, seq: e.seq, kind: 'notice', text: e.message ?? '' });
        break;
      case 'error':
        push({ id: `error-${e.seq}`, seq: e.seq, kind: 'error', text: e.message ?? '' });
        break;
      case 'state':
        if (e.state === 'ready' && v.busy) {
          v.busy = false;
          v.prompted = false;
          abandon(v, edit, e.at);
        }
        if (e.state === 'stopped' || e.state === 'failed') {
          v.busy = false;
          v.prompted = false;
          abandon(v, edit, e.at);
        }
        if (e.state === 'starting' || e.state === 'stopped' || e.state === 'failed') {
          v.busy = false;
          v.prompted = false;
          for (const i of v.asks.values()) {
            const b = v.blocks[i];
            if (b?.kind === 'permission' && !b.outcome) {
              edit(i, (x) => {
                (x as Extract<Block, { kind: 'permission' }>).outcome = { outcome: 'cancelled' };
                return x;
              });
            }
          }
        }
        break;
      case 'permission': {
        if (!e.reqId) break;
        push({ id: `perm-${e.reqId}`, seq: e.seq, kind: 'permission', reqId: e.reqId, toolCall: e.toolCall, options: e.options ?? [] });
        v.asks.set(e.reqId, v.blocks.length - 1);
        break;
      }
      case 'permission_resolved': {
        const i = e.reqId ? v.asks.get(e.reqId) : undefined;
        if (i === undefined) break;
        const outcome = e.outcome as Outcome | undefined;
        edit(i, (b) => {
          (b as Extract<Block, { kind: 'permission' }>).outcome = outcome ?? { outcome: 'cancelled' };
          return b;
        });
        break;
      }
      case 'update':
        if (e.update) applyUpdate(v, e, e.update, push, edit, last);
        break;
    }
  }
  return v;
}

function applyUpdate(
  v: AcpView,
  e: AcpEvent,
  u: Update,
  push: (b: Block) => Block,
  edit: (i: number, f: (b: Block) => Block) => void,
  last: () => Block | undefined,
) {
  switch (u.sessionUpdate) {
    case 'agent_message_chunk':
    case 'agent_thought_chunk': {
      const kind = u.sessionUpdate === 'agent_message_chunk' ? 'agent' : 'thought';
      const t = text(u.content);
      if (!t) return;
      const l = last();
      if (l && l.kind === kind) {
        edit(v.blocks.length - 1, (b) => {
          (b as { text: string }).text += t;
          return b;
        });
      } else push({ id: `${kind}-${e.seq}`, seq: e.seq, kind, text: t });
      return;
    }
    case 'user_message_chunk': {
      if (v.prompted) return;
      const t = text(u.content);
      if (!t) return;
      const l = last();
      if (l && l.kind === 'user') {
        edit(v.blocks.length - 1, (b) => {
          (b as { text: string }).text += t;
          return b;
        });
      } else push({ id: `user-${e.seq}`, seq: e.seq, kind: 'user', text: t });
      return;
    }
    case 'tool_call':
    case 'tool_call_update': {
      const id = u.toolCallId as string | undefined;
      if (!id) return;
      const todos = (u.rawInput as { todos?: unknown } | null | undefined)?.todos;
      const known = v.tools.get(id);
      const prior = known === undefined ? undefined : v.blocks[known];
      const title = typeof u.title === 'string' ? u.title : prior?.kind === 'tool' ? prior.call.title : '';
      if (Array.isArray(todos) && /^todo[ _-]?write$/i.test(title ?? '')) v.plan = todosPlan(todos);
      const at = known;
      if (at === undefined) {
        const call = mergeCall(undefined, u as unknown as AcpToolCall);
        push({ id: `tool-${id}`, seq: e.seq, kind: 'tool', call, at: e.at, endAt: closed(call) ? e.at : undefined });
        v.tools.set(id, v.blocks.length - 1);
      } else {
        edit(at, (b) => {
          const t = b as Extract<Block, { kind: 'tool' }>;
          t.call = mergeCall(t.call, u as unknown as AcpToolCall);
          if (closed(t.call) && t.endAt === undefined) t.endAt = e.at;
          return b;
        });
      }
      return;
    }
    case 'plan':
      v.plan = Array.isArray(u.entries) ? (u.entries as AcpPlanEntry[]) : [];
      return;
    case 'current_mode_update':
      if (typeof u.currentModeId === 'string') v.mode = u.currentModeId;
      return;
    case 'available_commands_update':
      v.commands = Array.isArray(u.availableCommands) ? (u.availableCommands as AcpCommand[]) : null;
      return;
    case 'session_info_update':
      if (typeof u.title === 'string') v.title = u.title;
      return;
    case 'usage_update':
      if (typeof u.used === 'number' && typeof u.size === 'number') v.usage = { used: u.used, size: u.size };
      return;
  }
}

export function pendingAsks(v: AcpView): Extract<Block, { kind: 'permission' }>[] {
  const out: Extract<Block, { kind: 'permission' }>[] = [];
  for (const i of v.asks.values()) {
    const b = v.blocks[i];
    if (b?.kind === 'permission' && !b.outcome) out.push(b);
  }
  return out.sort((a, b) => a.seq - b.seq);
}
