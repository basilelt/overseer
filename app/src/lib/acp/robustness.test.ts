import { describe, expect, it } from 'vitest';
import { entryOf, toolOf } from './entries';
import { acpProgress, delegateOf, harnessOf, planSteps } from './progress';
import { EMPTY_VIEW, reduce } from './reduce';
import type { AcpEvent, AcpSession } from './types';

function rng(seed: number) {
  let s = seed >>> 0;
  return () => {
    s = (Math.imul(s, 1664525) + 1013904223) >>> 0;
    return s / 4294967296;
  };
}

const KEYS = ['content', 'text', 'type', 'status', 'kind', 'title', 'rawInput', 'rawOutput', 'locations', 'path', 'todos', 'entries', 'priority', 'toolCallId', 'subagent_type', 'models', 'availableModels', 'currentModelId', 'agentInfo', 'name', '__proto__', 'constructor', 'toString', 'hasOwnProperty', 'options', 'sessionUpdate', 'oldText', 'newText', 'command', 'cmd'];
const WORDS = ['pending', 'in_progress', 'completed', 'failed', 'high', 'text', 'diff', 'content', 'tool_call', 'tool_call_update', 'plan', 'execute', 'edit', '__proto__', 'constructor', 'todowrite', 'agent_message_chunk', ''];

function junk(r: () => number, depth = 0): unknown {
  const k = Math.floor(r() * (depth > 3 ? 7 : 10));
  switch (k) {
    case 0:
      return null;
    case 1:
      return undefined;
    case 2:
      return r() < 0.5;
    case 3:
      return [NaN, Infinity, -1, 0, 1e308, 7][Math.floor(r() * 6)];
    case 4:
      return WORDS[Math.floor(r() * WORDS.length)];
    case 5:
      return 'x'.repeat(Math.floor(r() * 50));
    case 6:
      return {};
    case 7:
    case 8: {
      const o: Record<string, unknown> = {};
      const n = Math.floor(r() * 6);
      for (let i = 0; i < n; i++) Object.defineProperty(o, KEYS[Math.floor(r() * KEYS.length)], { value: junk(r, depth + 1), enumerable: true, configurable: true, writable: true });
      return o;
    }
    default: {
      const n = Math.floor(r() * 5);
      return Array.from({ length: n }, () => junk(r, depth + 1));
    }
  }
}

const SU = ['tool_call', 'tool_call_update', 'plan', 'agent_message_chunk', 'agent_thought_chunk', 'user_message_chunk', 'current_mode_update', 'available_commands_update', 'session_info_update', 'usage_update'];
const T = ['prompt', 'update', 'turn_end', 'state', 'permission', 'permission_resolved', 'notice', 'error'];

function event(r: () => number, seq: number): AcpEvent {
  const base = junk(r) as Record<string, unknown>;
  const e: Record<string, unknown> = { ...(base && typeof base === 'object' && !Array.isArray(base) ? base : {}), seq, t: T[Math.floor(r() * T.length)] };
  if (e.t === 'update' || r() < 0.2) e.update = { ...(junk(r) as object), sessionUpdate: SU[Math.floor(r() * SU.length)], toolCallId: r() < 0.7 ? `c${Math.floor(r() * 4)}` : junk(r) };
  if (r() < 0.5) e.content = junk(r);
  if (r() < 0.3) e.options = junk(r);
  return e as unknown as AcpEvent;
}

describe('ACP parsers on malformed agent data', () => {
  it('toolOf survives a content field that is not an array', () => {
    for (const content of ['text', 5, {}, null, true, [null, 3, 'x', {}, { type: 'content' }, { type: 'content', content: 7 }]]) {
      expect(() => toolOf({ toolCallId: 'c', content } as never)).not.toThrow();
    }
  });

  it('toolOf maps prototype-key kinds to other', () => {
    expect(toolOf({ toolCallId: 'c', kind: '__proto__' }).kind).toBe('other');
    expect(toolOf({ toolCallId: 'c', kind: 'constructor' }).kind).toBe('other');
    expect(toolOf({ toolCallId: 'c', kind: 'toString' }).kind).toBe('other');
  });

  it('toolOf keeps string fields strings', () => {
    const t = toolOf({ toolCallId: 'c', title: { a: 1 }, locations: [{ path: 5 }], content: [{ type: 'diff', path: 3, newText: 9 }] } as never);
    expect(typeof t.label).toBe('string');
    expect(t.path === undefined || typeof t.path === 'string').toBe(true);
  });

  it('harnessOf survives models that are not lists', () => {
    expect(() => harnessOf({ models: { availableModels: 'x', currentModelId: 3 }, agentInfo: 'a' } as unknown as AcpSession)).not.toThrow();
    expect(() => harnessOf({ models: { availableModels: [null, 1, {}] } } as unknown as AcpSession)).not.toThrow();
  });

  it('planSteps and delegateOf survive anything', () => {
    for (let s = 1; s <= 300; s++) {
      const r = rng(s);
      expect(() => planSteps(junk(r) as never)).not.toThrow();
      expect(() => planSteps([junk(r), junk(r), junk(r)] as never)).not.toThrow();
      expect(() => delegateOf({ toolCallId: 'c', rawInput: junk(r), title: junk(r) } as never)).not.toThrow();
    }
  });

  it('the reducer, entries and progress never throw on random event streams', () => {
    for (let s = 1; s <= 400; s++) {
      const r = rng(s * 7919);
      const evs = Array.from({ length: 1 + Math.floor(r() * 25) }, (_, i) => event(r, i + 1));
      let v = EMPTY_VIEW;
      expect(() => {
        v = reduce(v, evs.slice(0, 10));
        v = reduce(v, evs.slice(10));
        for (const b of v.blocks) entryOf(b);
        acpProgress(v, junk(r) as never);
      }, `seed ${s}`).not.toThrow();
    }
  });

  it('a malformed event does not drop the events after it', () => {
    const v = reduce(EMPTY_VIEW, [
      { seq: 1, t: 'prompt', content: 'oops' } as never,
      { seq: 2, t: 'update', update: { sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: 'ok' } } },
    ]);
    expect(v.blocks.some((b) => b.kind === 'agent')).toBe(true);
    expect(v.cursor).toBe(2);
  });
});

describe('ACP hardening found in review', () => {
  const perm = (extra: object = {}) => ({ seq: 2, t: 'permission', reqId: 'p1', options: [{ optionId: 'a' }, { optionId: 'a', name: 'dup' }], ...extra }) as AcpEvent;
  it('fills in option fields and drops duplicate option ids', () => {
    const v = reduce(EMPTY_VIEW, [perm()]);
    const b = v.blocks[0] as { options: { kind: string; name: string }[] };
    expect(b.options).toHaveLength(1);
    expect(typeof b.options[0].kind).toBe('string');
  });
  it('closes pending asks when the session stops', () => {
    const v = reduce(EMPTY_VIEW, [{ seq: 1, t: 'prompt', content: [] } as AcpEvent, perm(), { seq: 3, t: 'state', state: 'stopped' } as AcpEvent]);
    expect(v.asks.size).toBe(1);
    expect((v.blocks[1] as { outcome?: unknown }).outcome).toEqual({ outcome: 'cancelled' });
  });
  it('keeps the delegate and the command when the input is huge', () => {
    const v = reduce(EMPTY_VIEW, [{ seq: 1, t: 'prompt', content: [] } as AcpEvent, { seq: 2, t: 'update', update: { sessionUpdate: 'tool_call', toolCallId: 'a', rawInput: { subagent_type: 'x', prompt: 'p'.repeat(300_000) } } } as AcpEvent]);
    expect(acpProgress(v).agents).toHaveLength(1);
  });
  it('keeps unanswered asks through compaction', () => {
    const evs: AcpEvent[] = [perm({ seq: 1 })];
    for (let i = 0; i < 4100; i++) evs.push({ seq: i + 2, t: 'update', update: { sessionUpdate: 'tool_call', toolCallId: `c${i}`, status: 'completed' } } as AcpEvent);
    const v = reduce(EMPTY_VIEW, evs);
    expect([...v.asks.keys()]).toEqual(['p1']);
  });
});
