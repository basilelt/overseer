import { CALL_BUDGET, capPayload, clip, isObj, KEEP_BLOCKS, MAX_BLOCKS, MAX_LOCATIONS, MAX_PARTS, MAX_PATH, MAX_PLAN, MAX_PLAN_TEXT, MAX_TEXT, PART_TEXT } from './limits';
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
  dropped: ReadonlySet<string>;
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
  dropped: new Set(),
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
  for (const o of todos) {
    if (!isObj(o) || typeof o.content !== 'string') continue;
    const e: AcpPlanEntry = { content: clip(o.content, MAX_PLAN_TEXT), status: typeof o.status === 'string' && STATUS.has(o.status) ? (o.status as AcpPlanEntry['status']) : 'pending' };
    if (o.priority === 'high' || o.priority === 'medium' || o.priority === 'low') e.priority = o.priority;
    out.push(e);
    if (out.length >= MAX_PLAN) break;
  }
  return out;
}

const str = (v: unknown): string | undefined => (typeof v === 'string' ? clip(v, MAX_TEXT) : undefined);

function cleanContent(v: unknown): AcpToolCall['content'] {
  if (!Array.isArray(v)) return undefined;
  const out: unknown[] = [];
  let budget = CALL_BUDGET;
  const str = (x: unknown): string | undefined => {
    if (typeof x !== 'string') return undefined;
    const t = clip(x, Math.min(PART_TEXT, Math.max(budget, 0)));
    budget -= t.length;
    return t;
  };
  for (const p of v) {
    if (!isObj(p)) continue;
    if (p.type === 'diff') out.push({ type: 'diff', path: clip(typeof p.path === 'string' ? p.path : '', MAX_PATH), oldText: str(p.oldText) ?? null, newText: str(p.newText) ?? '' });
    else if (p.type === 'content' && isObj(p.content)) out.push({ type: 'content', content: { type: clip(typeof p.content.type === 'string' ? p.content.type : '', 40), text: str(p.content.text) } });
    else if (p.type === 'terminal') out.push({ type: 'terminal', terminalId: clip(typeof p.terminalId === 'string' ? p.terminalId : '', 200) });
    else out.push({ type: 'other', name: clip(String(p.type), 40) });
    if (out.length >= MAX_PARTS) break;
  }
  return out as AcpToolCall['content'];
}

function cleanLocations(v: unknown): AcpToolCall['locations'] {
  if (!Array.isArray(v)) return undefined;
  const out: { path: string; line?: number }[] = [];
  for (const l of v) {
    if (!isObj(l) || typeof l.path !== 'string') continue;
    out.push({ path: clip(l.path, MAX_PATH), line: typeof l.line === 'number' ? l.line : undefined });
    if (out.length >= MAX_LOCATIONS) break;
  }
  return out;
}

function mergeCall(base: AcpToolCall | undefined, u: Record<string, unknown> & { toolCallId: string }): AcpToolCall {
  const out: AcpToolCall = { ...(base ?? {}), toolCallId: u.toolCallId };
  const set = (k: keyof AcpToolCall, v: unknown) => {
    if (v !== undefined && v !== null) (out as unknown as Record<string, unknown>)[k] = v;
  };
  set('title', str(u.title));
  set('kind', str(u.kind));
  set('status', str(u.status));
  set('content', cleanContent(u.content));
  set('locations', cleanLocations(u.locations));
  set('rawInput', capPayload(u.rawInput));
  set('rawOutput', capPayload(u.rawOutput));
  return out;
}

function optionsOf(v: unknown): PermissionOption[] {
  if (!Array.isArray(v)) return [];
  const seen = new Set<string>();
  const out: PermissionOption[] = [];
  for (const o of v) {
    if (!isObj(o) || typeof o.optionId !== 'string' || seen.has(o.optionId)) continue;
    seen.add(o.optionId);
    out.push({ optionId: o.optionId, name: typeof o.name === 'string' && o.name ? o.name : o.optionId, kind: clip(typeof o.kind === 'string' ? o.kind : 'allow_once', 40) });
  }
  return out;
}

function compact(v: AcpView) {
  let drop = v.blocks.length - KEEP_BLOCKS;
  for (const i of v.asks.values()) {
    const b = v.blocks[i];
    if (b?.kind === 'permission' && !b.outcome && i < drop) drop = i;
  }
  v.blocks.splice(0, drop);
  const gone = new Set(v.dropped);
  for (const m of [v.tools, v.asks])
    for (const [k, i] of m) {
      if (i >= drop) m.set(k, i - drop);
      else {
        m.delete(k);
        if (m === v.tools) gone.add(k);
      }
    }
  for (const k of gone) {
    if (gone.size <= MAX_BLOCKS) break;
    gone.delete(k);
  }
  v.dropped = gone;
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
  if (!Array.isArray(events) || !events.length) return prev;
  const v: AcpView = { ...prev, blocks: prev.blocks.slice(), tools: new Map(prev.tools), asks: new Map(prev.asks) };
  const fresh = new Set<Block>();
  const write = (b: Block) => {
    if (stats) stats.writes++;
    return b;
  };
  const push = (b: Block) => {
    v.blocks.push(write(b));
    fresh.add(b);
    if (v.blocks.length > MAX_BLOCKS) compact(v);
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
    if (!isObj(e) || typeof e.seq !== 'number' || e.seq <= v.cursor) continue;
    v.cursor = e.seq;
    try {
      apply(e);
    } catch {
      continue;
    }
  }
  return v;

  function apply(e: AcpEvent) {
    switch (e.t) {
      case 'prompt': {
        v.busy = true;
        v.prompted = true;
        v.plan = [];
        if (typeof e.turn === 'number') v.turn = e.turn;
        const t = (Array.isArray(e.content) ? e.content : [])
          .map((c) => text(c) || (isObj(c) && (c.type === 'resource_link' || c.type === 'image') ? `[${c.type}]` : ''))
          .filter(Boolean)
          .join('\n');
        push({ id: `user-${e.seq}`, seq: e.seq, kind: 'user', text: t, at: e.at });
        break;
      }
      case 'turn_end': {
        v.busy = false;
        v.prompted = false;
        abandon(v, edit, e.at, e.stopReason === 'end_turn' && !e.error ? 'completed' : 'failed');
        if (typeof e.turn === 'number') v.turn = e.turn;
        if (!e.unsent && e.stopReason && (e.stopReason !== 'end_turn' || e.error)) push({ id: `end-${e.seq}`, seq: e.seq, kind: 'end', stopReason: clip(String(e.stopReason), 100), error: typeof e.error === 'string' ? clip(e.error, 2000) : undefined });
        break;
      }
      case 'sent':
        v.busy = true;
        v.prompted = true;
        v.plan = [];
        break;
      case 'taken_back':
        push({ id: `end-${e.seq}`, seq: e.seq, kind: 'end', stopReason: 'taken_back' });
        break;
      case 'notice':
        push({ id: `notice-${e.seq}`, seq: e.seq, kind: 'notice', text: str(e.message) ?? '' });
        break;
      case 'error':
        push({ id: `error-${e.seq}`, seq: e.seq, kind: 'error', text: str(e.message) ?? '' });
        break;
      case 'state':
        if (e.state === 'stopped' || e.state === 'failed') {
          v.busy = false;
          v.prompted = false;
          abandon(v, edit, e.at);
          for (const i of v.asks.values()) {
            const b = v.blocks[i];
            if (b?.kind === 'permission' && !b.outcome)
              edit(i, (x) => {
                (x as Extract<Block, { kind: 'permission' }>).outcome = { outcome: 'cancelled' };
                return x;
              });
          }
        }
        if (e.state === 'starting' || e.state === 'stopped' || e.state === 'failed') {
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
        if (typeof e.reqId !== 'string' || !e.reqId) break;
        push({ id: `perm-${e.reqId}-${e.seq}`, seq: e.seq, kind: 'permission', reqId: e.reqId, toolCall: isObj(e.toolCall) ? e.toolCall : undefined, options: optionsOf(e.options) });
        v.asks.set(e.reqId, v.blocks.length - 1);
        break;
      }
      case 'permission_resolved': {
        const i = typeof e.reqId === 'string' ? v.asks.get(e.reqId) : undefined;
        if (i === undefined) break;
        const outcome = e.outcome as Outcome | undefined;
        edit(i, (b) => {
          (b as Extract<Block, { kind: 'permission' }>).outcome = outcome ?? { outcome: 'cancelled' };
          return b;
        });
        break;
      }
      case 'update':
        if (isObj(e.update)) applyUpdate(v, e, e.update as Update, push, edit, last);
        break;
    }
  }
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
          const x = b as { text: string };
          if (x.text.length < MAX_TEXT) x.text = clip(x.text + t, MAX_TEXT);
          return b;
        });
      } else push({ id: `${kind}-${e.seq}`, seq: e.seq, kind, text: clip(t, MAX_TEXT) });
      return;
    }
    case 'user_message_chunk': {
      if (v.prompted) return;
      const t = text(u.content);
      if (!t) return;
      const l = last();
      if (l && l.kind === 'user') {
        edit(v.blocks.length - 1, (b) => {
          const x = b as { text: string };
          if (x.text.length < MAX_TEXT) x.text = clip(x.text + t, MAX_TEXT);
          return b;
        });
      } else push({ id: `user-${e.seq}`, seq: e.seq, kind: 'user', text: clip(t, MAX_TEXT) });
      return;
    }
    case 'tool_call':
    case 'tool_call_update': {
      const id = u.toolCallId;
      if (typeof id !== 'string' || !id || id.length > 200) return;
      const todos = (u.rawInput as { todos?: unknown } | null | undefined)?.todos;
      const known = v.tools.get(id);
      const prior = known === undefined ? undefined : v.blocks[known];
      const title = typeof u.title === 'string' ? u.title : prior?.kind === 'tool' ? (prior.call.title ?? '') : '';
      if (Array.isArray(todos) && /^todo[ _-]?write$/i.test(title)) v.plan = todosPlan(todos);
      const at = known;
      if (at === undefined) {
        if (u.sessionUpdate === 'tool_call_update' && v.dropped.has(id)) return;
        const call = mergeCall(undefined, u as never);
        push({ id: `tool-${id}`, seq: e.seq, kind: 'tool', call, at: e.at, endAt: closed(call) ? e.at : undefined });
        v.tools.set(id, v.blocks.length - 1);
      } else {
        edit(at, (b) => {
          const t = b as Extract<Block, { kind: 'tool' }>;
          t.call = mergeCall(t.call, u as never);
          if (closed(t.call) && t.endAt === undefined) t.endAt = e.at;
          return b;
        });
      }
      return;
    }
    case 'plan':
      v.plan = Array.isArray(u.entries) ? todosPlan(u.entries) : [];
      return;
    case 'current_mode_update':
      if (typeof u.currentModeId === 'string') v.mode = clip(u.currentModeId, 200);
      return;
    case 'available_commands_update':
      v.commands = Array.isArray(u.availableCommands) ? (u.availableCommands.filter((c) => isObj(c) && typeof c.name === 'string').slice(0, 500).map((c) => ({ name: clip(c.name as string, 200), description: typeof c.description === 'string' ? clip(c.description, 500) : undefined })) as AcpCommand[]) : null;
      return;
    case 'session_info_update':
      if (typeof u.title === 'string') v.title = clip(u.title, 500);
      return;
    case 'usage_update':
      if (Number.isFinite(u.used) && Number.isFinite(u.size) && typeof u.used === 'number' && typeof u.size === 'number') v.usage = { used: u.used, size: u.size };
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
