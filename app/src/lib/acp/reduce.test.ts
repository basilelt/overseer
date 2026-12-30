import { describe, expect, it } from 'vitest';
import { EMPTY_VIEW, pendingAsks, reduce } from './reduce';
import type { AcpEvent } from './types';

let seq = 0;
const ev = (e: Omit<AcpEvent, 'seq'>): AcpEvent => ({ seq: ++seq, ...e }) as AcpEvent;
const upd = (u: Record<string, unknown>) => ev({ t: 'update', update: u as never });
const msg = (text: string) => upd({ sessionUpdate: 'agent_message_chunk', content: { type: 'text', text } });
const think = (text: string) => upd({ sessionUpdate: 'agent_thought_chunk', content: { type: 'text', text } });

describe('acp reducer', () => {
  it('coalesces consecutive message chunks into one block', () => {
    seq = 0;
    const v = reduce(EMPTY_VIEW, [msg('he'), msg('llo'), msg(' world')]);
    expect(v.blocks).toHaveLength(1);
    expect(v.blocks[0]).toMatchObject({ kind: 'agent', text: 'hello world' });
    expect(v.cursor).toBe(3);
  });

  it('keeps message and thought chunks apart', () => {
    seq = 0;
    const v = reduce(EMPTY_VIEW, [think('a'), think('b'), msg('c'), think('d')]);
    expect(v.blocks.map((b) => b.kind)).toEqual(['thought', 'agent', 'thought']);
    expect((v.blocks[0] as { text: string }).text).toBe('ab');
  });

  it('does not mutate the previous view when it extends a block', () => {
    seq = 0;
    const a = reduce(EMPTY_VIEW, [msg('x')]);
    const b = reduce(a, [msg('y')]);
    expect((a.blocks[0] as { text: string }).text).toBe('x');
    expect((b.blocks[0] as { text: string }).text).toBe('xy');
  });

  it('ignores events at or before the cursor', () => {
    seq = 0;
    const events = [msg('a'), msg('b')];
    const a = reduce(EMPTY_VIEW, events);
    const b = reduce(a, events);
    expect(b.blocks).toHaveLength(1);
    expect((b.blocks[0] as { text: string }).text).toBe('ab');
  });

  it('returns the same view for no events', () => {
    expect(reduce(EMPTY_VIEW, [])).toBe(EMPTY_VIEW);
  });

  it('merges a tool_call_update into its tool_call by id', () => {
    seq = 0;
    const v = reduce(EMPTY_VIEW, [
      upd({ sessionUpdate: 'tool_call', toolCallId: 'c1', title: 'Run ls', kind: 'execute', status: 'pending' }),
      msg('between'),
      upd({ sessionUpdate: 'tool_call_update', toolCallId: 'c1', status: 'completed', content: [{ type: 'content', content: { type: 'text', text: 'ok' } }] }),
    ]);
    expect(v.blocks.map((b) => b.kind)).toEqual(['tool', 'agent']);
    const t = v.blocks[0] as { call: { title: string; status: string; kind: string; content: unknown[] } };
    expect(t.call).toMatchObject({ title: 'Run ls', status: 'completed', kind: 'execute' });
    expect(t.call.content).toHaveLength(1);
  });

  it('creates a tool block from an update that arrives first', () => {
    seq = 0;
    const v = reduce(EMPTY_VIEW, [upd({ sessionUpdate: 'tool_call_update', toolCallId: 'z', status: 'failed' })]);
    expect(v.blocks).toHaveLength(1);
  });

  it('replaces the plan on each plan update', () => {
    seq = 0;
    const v = reduce(EMPTY_VIEW, [
      upd({ sessionUpdate: 'plan', entries: [{ content: 'a', status: 'pending' }] }),
      upd({ sessionUpdate: 'plan', entries: [{ content: 'b', status: 'completed' }, { content: 'c', status: 'pending' }] }),
    ]);
    expect(v.plan?.map((p) => p.content)).toEqual(['b', 'c']);
  });

  it('tracks mode, commands, title and usage', () => {
    seq = 0;
    const v = reduce(EMPTY_VIEW, [
      upd({ sessionUpdate: 'current_mode_update', currentModeId: 'plan' }),
      upd({ sessionUpdate: 'available_commands_update', availableCommands: [{ name: 'x' }] }),
      upd({ sessionUpdate: 'session_info_update', title: 'T' }),
      upd({ sessionUpdate: 'usage_update', used: 5, size: 10 }),
    ]);
    expect(v).toMatchObject({ mode: 'plan', title: 'T', usage: { used: 5, size: 10 } });
    expect(v.commands).toEqual([{ name: 'x' }]);
  });

  it('follows prompt and turn_end for busy and shows only abnormal ends', () => {
    seq = 0;
    let v = reduce(EMPTY_VIEW, [ev({ t: 'prompt', turn: 1, content: [{ type: 'text', text: 'hi' }] })]);
    expect(v.busy).toBe(true);
    expect(v.blocks[0]).toMatchObject({ kind: 'user', text: 'hi' });
    v = reduce(v, [ev({ t: 'turn_end', turn: 1, stopReason: 'end_turn', text: '' })]);
    expect(v.busy).toBe(false);
    expect(v.blocks).toHaveLength(1);
    v = reduce(v, [ev({ t: 'prompt', turn: 2, content: [{ type: 'text', text: 'again' }] }), ev({ t: 'turn_end', turn: 2, stopReason: 'cancelled', text: '' })]);
    expect(v.blocks[v.blocks.length - 1]).toMatchObject({ kind: 'end', stopReason: 'cancelled' });
  });

  it('records a failed turn with its error', () => {
    seq = 0;
    const v = reduce(EMPTY_VIEW, [ev({ t: 'turn_end', turn: 1, stopReason: 'error', error: 'boom', text: '' })]);
    expect(v.blocks[0]).toMatchObject({ kind: 'end', error: 'boom' });
  });

  it('skips a user echo while a prompt of ours is running, keeps replayed history', () => {
    seq = 0;
    const echo = upd({ sessionUpdate: 'user_message_chunk', content: { type: 'text', text: 'hi' } });
    let v = reduce(EMPTY_VIEW, [ev({ t: 'prompt', turn: 1, content: [{ type: 'text', text: 'hi' }] }), echo]);
    expect(v.blocks).toHaveLength(1);
    v = reduce(EMPTY_VIEW, [upd({ sessionUpdate: 'user_message_chunk', content: { type: 'text', text: 'a' } }), upd({ sessionUpdate: 'user_message_chunk', content: { type: 'text', text: 'b' } })]);
    expect(v.blocks).toMatchObject([{ kind: 'user', text: 'ab' }]);
  });

  it('keeps a permission pending until it is resolved', () => {
    seq = 0;
    const options = [{ optionId: 'allow', name: 'Allow', kind: 'allow_once' }];
    let v = reduce(EMPTY_VIEW, [ev({ t: 'permission', reqId: 'p1', toolCall: { toolCallId: 'c' }, options })]);
    expect(pendingAsks(v).map((a) => a.reqId)).toEqual(['p1']);
    v = reduce(v, [ev({ t: 'permission_resolved', reqId: 'p1', outcome: { outcome: 'selected', optionId: 'allow' } })]);
    expect(pendingAsks(v)).toEqual([]);
    expect(v.blocks[0]).toMatchObject({ kind: 'permission', outcome: { outcome: 'selected', optionId: 'allow' } });
  });

  it('gives every permission block its own id when a restarted agent reuses a request id', () => {
    seq = 0;
    const options = [{ optionId: 'allow', name: 'Allow', kind: 'allow_once' }];
    const v = reduce(EMPTY_VIEW, [
      ev({ t: 'permission', reqId: 'p1', toolCall: { toolCallId: 'a' }, options }),
      ev({ t: 'permission_resolved', reqId: 'p1', outcome: { outcome: 'selected', optionId: 'allow' } }),
      ev({ t: 'permission', reqId: 'p1', toolCall: { toolCallId: 'b' }, options }),
    ]);
    expect(new Set(v.blocks.map((b) => b.id)).size).toBe(2);
    expect(pendingAsks(v).map((a) => a.toolCall?.toolCallId)).toEqual(['b']);
  });

  it.each(['starting', 'stopped', 'failed'])('cancels a permission the agent can no longer answer when the session goes %s', (state) => {
    seq = 0;
    const options = [{ optionId: 'allow', name: 'Allow', kind: 'allow_once' }];
    const v = reduce(EMPTY_VIEW, [ev({ t: 'prompt', turn: 1, content: [{ type: 'text', text: 'x' }] }), ev({ t: 'permission', reqId: 'p1', toolCall: { toolCallId: 'c' }, options }), ev({ t: 'state', state })]);
    expect(pendingAsks(v)).toEqual([]);
    expect(v.busy).toBe(state === 'starting');
    expect(v.blocks[1]).toMatchObject({ kind: 'permission', outcome: { outcome: 'cancelled' } });
  });

  it('ignores a resolution for an unknown request', () => {
    seq = 0;
    const v = reduce(EMPTY_VIEW, [ev({ t: 'permission_resolved', reqId: 'nope', outcome: { outcome: 'cancelled' } })]);
    expect(v.blocks).toEqual([]);
  });

  it('clears busy when the agent stops or fails', () => {
    seq = 0;
    const v = reduce(EMPTY_VIEW, [ev({ t: 'prompt', turn: 1, content: [] }), ev({ t: 'state', state: 'failed', error: 'x' })]);
    expect(v.busy).toBe(false);
  });

  it('turns notices and errors into blocks', () => {
    seq = 0;
    const v = reduce(EMPTY_VIEW, [ev({ t: 'notice', message: 'n' }), ev({ t: 'error', message: 'e' })]);
    expect(v.blocks.map((b) => b.kind)).toEqual(['notice', 'error']);
  });

  it('reads the plan from a todo tool call when the agent sends no plan update (opencode)', () => {
    seq = 0;
    const v = reduce(EMPTY_VIEW, [
      upd({ sessionUpdate: 'tool_call', toolCallId: 't', title: 'todowrite', kind: 'other', status: 'pending', rawInput: {} }),
      upd({ sessionUpdate: 'tool_call_update', toolCallId: 't', status: 'in_progress', rawInput: { todos: [{ content: 'a', status: 'completed', priority: 'high' }, { content: 'b', status: 'bogus' }, { nope: 1 }, null] } }),
      upd({ sessionUpdate: 'tool_call_update', toolCallId: 't', status: 'completed', title: '2 todos' }),
    ]);
    expect(v.plan).toEqual([{ content: 'a', status: 'completed', priority: 'high' }, { content: 'b', status: 'pending' }]);
  });

  it('lets the latest of a plan update and a todo call win', () => {
    seq = 0;
    const v = reduce(EMPTY_VIEW, [
      upd({ sessionUpdate: 'tool_call', toolCallId: 't', title: 'TodoWrite', rawInput: { todos: [{ content: 'old', status: 'pending' }] } }),
      upd({ sessionUpdate: 'plan', entries: [{ content: 'new', status: 'pending' }] }),
    ]);
    expect(v.plan).toEqual([{ content: 'new', status: 'pending' }]);
  });

  it('closes tool calls the agent left open when the turn ends or the session stops', () => {
    seq = 0;
    const open = (id: string) => upd({ sessionUpdate: 'tool_call', toolCallId: id, status: 'in_progress' });
    const user = ev({ t: 'prompt', turn: 1, content: [{ type: 'text', text: 'x' }] });
    const v = reduce(EMPTY_VIEW, [user, open('a'), upd({ sessionUpdate: 'tool_call_update', toolCallId: 'a', status: 'completed' }), open('b'), ev({ t: 'turn_end', turn: 1, stopReason: 'cancelled', at: 5 })]);
    const calls = v.blocks.filter((b) => b.kind === 'tool').map((b) => (b as { call: { status?: string } }).call.status);
    expect(calls).toEqual(['completed', 'failed']);
    const s = reduce(EMPTY_VIEW, [user, open('c'), ev({ t: 'state', state: 'stopped' })]);
    expect((s.blocks[1] as { call: { status?: string } }).call.status).toBe('failed');
  });

  it('leaves tool calls of earlier turns alone when a later turn ends', () => {
    seq = 0;
    const v = reduce(EMPTY_VIEW, [ev({ t: 'prompt', turn: 1, content: [] }), upd({ sessionUpdate: 'tool_call', toolCallId: 'a', status: 'in_progress' }), ev({ t: 'prompt', turn: 2, content: [] }), ev({ t: 'turn_end', turn: 2, stopReason: 'end_turn' })]);
    expect((v.blocks[1] as { call: { status?: string } }).call.status).toBe('in_progress');
  });

  it('ignores a todos field on a tool that is not a todo tool', () => {
    seq = 0;
    const v = reduce(EMPTY_VIEW, [upd({ sessionUpdate: 'plan', entries: [{ content: 'keep', status: 'pending' }] }), upd({ sessionUpdate: 'tool_call', toolCallId: 'f', title: 'POST /todos', kind: 'fetch', rawInput: { todos: [] } })]);
    expect(v.plan).toEqual([{ content: 'keep', status: 'pending' }]);
  });

  it('marks tools still open at a normal end of turn as completed', () => {
    seq = 0;
    const ended = reduce(EMPTY_VIEW, [ev({ t: 'prompt', turn: 1, content: [] }), upd({ sessionUpdate: 'tool_call', toolCallId: 'a', status: 'in_progress' }), ev({ t: 'turn_end', turn: 1, stopReason: 'end_turn' })]);
    expect((ended.blocks[1] as { call: { status?: string } }).call.status).toBe('completed');
  });

  it('stays busy while the agent starts for a message that was already accepted', () => {
    seq = 0;
    const v = reduce(EMPTY_VIEW, [ev({ t: 'prompt', turn: 1, content: [{ type: 'text', text: 'hi' }] }), ev({ t: 'state', state: 'starting' }), ev({ t: 'state', state: 'ready' })]);
    expect(v.busy).toBe(true);
  });

  it('shows an unsent message once, and works on it when it is sent later', () => {
    seq = 0;
    const kept = reduce(EMPTY_VIEW, [ev({ t: 'prompt', turn: 1, content: [{ type: 'text', text: 'hi' }] }), ev({ t: 'turn_end', turn: 1, stopReason: 'error', error: 'sign in', unsent: true })]);
    expect(kept.busy).toBe(false);
    expect(kept.blocks.map((b) => b.kind)).toEqual(['user']);
    const sent = reduce(kept, [ev({ t: 'sent', turn: 1 })]);
    expect(sent.busy).toBe(true);
    expect(sent.blocks).toHaveLength(1);
    const back = reduce(kept, [ev({ t: 'taken_back', turn: 1 })]);
    expect(back.blocks.at(-1)).toMatchObject({ kind: 'end', stopReason: 'taken_back' });
  });
});

describe('acp reducer plan across turns', () => {
  it('clears the previous turn plan when a new prompt starts', () => {
    seq = 0;
    const a = reduce(EMPTY_VIEW, [upd({ sessionUpdate: 'plan', entries: [{ content: 'a', status: 'completed' }] })]);
    expect(a.plan).toHaveLength(1);
    const b = reduce(a, [ev({ t: 'prompt', content: [{ type: 'text', text: 'next' }] })]);
    expect(b.plan).toEqual([]);
  });

  it('keeps a plan sent during the new turn', () => {
    seq = 0;
    const a = reduce(EMPTY_VIEW, [ev({ t: 'prompt', content: [] }), upd({ sessionUpdate: 'plan', entries: [{ content: 'a', status: 'pending' }] })]);
    expect(a.plan).toHaveLength(1);
  });

  it('ignores a late update for a tool block that compaction already dropped', async () => {
    seq = 0;
    const { MAX_BLOCKS } = await import('./limits');
    const first = upd({ sessionUpdate: 'tool_call', toolCallId: 'old', title: 'Run ls', status: 'in_progress' });
    const flood = Array.from({ length: MAX_BLOCKS + 5 }, (_, i) => ev({ t: 'notice', message: `n${i}` } as never));
    const v = reduce(EMPTY_VIEW, [first, ...flood]);
    expect(v.blocks.some((b) => b.kind === 'tool')).toBe(false);
    const late = reduce(v, [upd({ sessionUpdate: 'tool_call_update', toolCallId: 'old', status: 'completed' })]);
    expect(late.blocks.some((b) => b.kind === 'tool')).toBe(false);
    expect(late.blocks).toHaveLength(v.blocks.length);
  });
});
