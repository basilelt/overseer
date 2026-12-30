import { describe, expect, it } from 'vitest';
import { entryOf, settled, toolOf } from './entries';
import type { Block } from './reduce';

describe('acp entries', () => {
  it('maps an execute tool to a bash step with its command and output', () => {
    const t = toolOf({ toolCallId: 'c', title: 'Run ls', kind: 'execute', status: 'completed', rawInput: { command: 'ls -la' }, content: [{ type: 'content', content: { type: 'text', text: 'a\nb' } }] });
    expect(t).toMatchObject({ kind: 'bash', command: 'ls -la', output: 'a\nb', state: 'done', label: 'Run ls' });
  });

  it('maps a diff to an edit with old and new text', () => {
    const t = toolOf({ toolCallId: 'c', kind: 'edit', status: 'in_progress', content: [{ type: 'diff', path: '/a.ts', oldText: null, newText: 'x' }] });
    expect(t).toMatchObject({ kind: 'edit', path: '/a.ts', diff: { old: '', new: 'x' }, state: 'running' });
  });

  it('keeps every file of an edit that spans several', () => {
    const t = toolOf({ toolCallId: 'c', kind: 'edit', content: [{ type: 'diff', path: '/a.ts', oldText: 'a', newText: 'b' }, { type: 'diff', path: '/b.ts', newText: 'c' }], locations: [{ path: '/a.ts' }, { path: '/c.ts' }] });
    expect(t.path).toBe('/a.ts');
    expect(t.more).toEqual([{ path: '/b.ts', diff: { old: '', new: 'c' } }, { path: '/c.ts' }]);
    expect(toolOf({ toolCallId: 'c', kind: 'read', locations: [{ path: '/a.ts' }] }).more).toBeUndefined();
  });

  it('shows failed state, array commands and raw output fallbacks', () => {
    const t = toolOf({ toolCallId: 'c', kind: 'execute', status: 'failed', rawInput: { cmd: ['git', 'status'] }, rawOutput: { code: 1 } });
    expect(t).toMatchObject({ state: 'failed', command: 'git status' });
    expect(t.output).toContain('"code": 1');
    expect(toolOf({ toolCallId: 'x', rawOutput: 'plain' }).output).toBe('plain');
  });

  it('uses unknown kinds as other and the id as the label', () => {
    expect(toolOf({ toolCallId: 'abc', kind: 'think' })).toMatchObject({ kind: 'other', label: 'abc' });
  });

  it('builds one cached entry per block and none for thoughts', () => {
    const b: Block = { id: 'agent-1', seq: 1, kind: 'agent', text: 'hi' };
    expect(entryOf(b)).toMatchObject({ kind: 'assistant', text: 'hi' });
    expect(entryOf(b)).toBe(entryOf(b));
    expect(entryOf({ id: 't', seq: 2, kind: 'thought', text: 'x' })).toBeNull();
    expect(entryOf({ id: 'u', seq: 3, kind: 'user', text: 'q', at: 1000 })).toMatchObject({ kind: 'user', at: '1970-01-01T00:00:01.000Z' });
    expect(entryOf({ id: 'n', seq: 4, kind: 'notice', text: 'n' })).toMatchObject({ kind: 'notice' });
  });

  it('settles a sub-agent that was still running when the turn ended', () => {
    const running = { id: 'x', seq: 1, rev: 0, at: null, kind: 'tool', tool: { name: 'task', kind: 'task', label: 'Explore', state: 'running', agent: { agentId: 'a', type: 'Explore', description: 'Map', state: 'running', background: false, startedAt: null, endedAt: null, tokens: 0, toolCount: 0, lastActivity: null } } } as never;
    expect(settled(running, true)).toBe(running);
    expect(settled(running, false).tool?.agent?.state).toBe('stopped');
    const done = { ...(running as object), tool: { name: 'task', kind: 'task', label: 'x', state: 'done', agent: { state: 'done' } } } as never;
    expect(settled(done, false)).toBe(done);
  });
});
