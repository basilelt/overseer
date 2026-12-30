import { describe, expect, it } from 'vitest';
import { defaultCwd, filterAgents, sortAgents, sortSessions } from './pick';
import type { AcpAgent, AcpSession } from './types';

const a = (id: string, installed: boolean, available: boolean): AcpAgent => ({ id, name: id.toUpperCase(), agent: null, installed, available, via: null, install: '' });

describe('acp picking', () => {
  it('lists installed agents first, then runnable, then the rest, keeping catalog order', () => {
    const l = [a('z', false, false), a('y', false, true), a('x', true, true), a('w', true, true)];
    expect(sortAgents(l).map((x) => x.id)).toEqual(['x', 'w', 'y', 'z']);
  });

  it('filters by name or id', () => {
    const l = [a('goose', true, true), a('qwen', false, true)];
    expect(filterAgents(l, 'GOO').map((x) => x.id)).toEqual(['goose']);
    expect(filterAgents(l, ' ').length).toBe(2);
  });

  it('defaults the folder to the selected session, then the workspace, then the first project', () => {
    const base = { lines: [{ line: { id: 'l', worktreePath: '/wt' } }], terms: [{ id: 't', cwd: '/term' }], projects: [{ path: '/p' }] };
    expect(defaultCwd({ ...base, selected: { lineId: 'l' } })).toBe('/wt');
    expect(defaultCwd({ ...base, selected: { termId: 't' } })).toBe('/term');
    expect(defaultCwd({ ...base, workspace: { cwd: null, path: '/ws' } })).toBe('/ws');
    expect(defaultCwd({ ...base, workspace: { cwd: '/c', path: '/ws' } })).toBe('/c');
    expect(defaultCwd({ ...base })).toBe('/p');
    expect(defaultCwd({ lines: [], terms: [], projects: [] })).toBe('');
  });

  it('sorts sessions by last update', () => {
    const s = [{ id: 'a', updatedAt: 1 }, { id: 'b', updatedAt: 3 }, { id: 'c' }] as AcpSession[];
    expect(sortSessions(s).map((x) => x.id)).toEqual(['b', 'a', 'c']);
  });
});
