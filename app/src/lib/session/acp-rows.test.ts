import { describe, expect, it } from 'vitest';
import { applyEvent, EMPTY_SNAPSHOT, touchedKey, type Snapshot } from '../reduce';
import type { AcpRow, DaemonEvent, Workspace } from '../types';
import { attention } from '../attention';
import { spaces } from '../workspace/spaces';
import { acpKey, isAcpKey, waitingRow, withAcp, withAcpWs } from './acp-rows';
import type { SidebarItem } from './grouping';

const row = (over: Partial<AcpRow> = {}): AcpRow => ({ id: 's1', agent: 'qwen', name: 'Qwen Code', cwd: '/work/shop/api', state: 'busy', needsInput: true, updatedAt: 5, ...over });
const ws = (id: string, path: string): Workspace => ({ id, name: id, path, rank: 0, pinned: false, archived: false, auto: false, tabs: [] }) as unknown as Workspace;
const event = (type: string, data: unknown) => ({ id: '1', type, at: '', data }) as DaemonEvent;
const item = { key: 'line:a', kind: 'claude', group: 'running', state: 'running', title: 'a', at: '' } as SidebarItem;

describe('ACP rows in the sidebar', () => {
  it('lists only the sessions that wait for the user, like a waiting terminal', () => {
    const items = withAcp([item], [row(), row({ id: 's2', needsInput: false }), row({ id: 's3', needsInput: false, state: 'auth_required', title: 'Port it' })]);
    expect(items.map((i) => [i.key, i.state, i.group, i.title])).toEqual([
      ['line:a', 'running', 'running', 'a'],
      ['acp:s1', 'attention', 'needs_input', 'Qwen Code'],
      ['acp:s3', 'attention', 'needs_input', 'Port it'],
    ]);
  });

  it('keeps the same objects when nothing waits', () => {
    const items = [item];
    const map = new Map([['line:a', 'w1']]);
    expect(withAcp(items, undefined)).toBe(items);
    expect(withAcp(items, [row({ needsInput: false })])).toBe(items);
    expect(withAcpWs(map, [row({ needsInput: false })], [])).toBe(map);
  });

  it('files the session under the workspace of its folder and raises its count and banner', () => {
    const all = [ws('shop', '/work/shop'), ws('api', '/work/shop/api'), ws('other', '/work/other')];
    const items = withAcp([], [row()]);
    const by = withAcpWs(new Map(), [row()], all);
    expect(by.get('acp:s1')).toBe('api');
    expect(attention(items, by)).toMatchObject([{ key: 'acp:s1', title: 'Qwen Code', workspaceId: 'api' }]);
    expect(spaces(all, items, by, '').rows.find((r) => r.id === 'api')?.summary.counts.attention).toBe(1);
  });

  it('finds the waiting row of a tab', () => {
    expect(isAcpKey(acpKey('s1'))).toBe(true);
    expect(isAcpKey('line:s1')).toBe(false);
    expect(waitingRow('acp:s1', [row()])?.id).toBe('s1');
    expect(waitingRow('acp:s1', [row({ needsInput: false })])).toBeUndefined();
  });
});

describe('ACP events', () => {
  it('adds, changes and removes a session, and keeps the snapshot when nothing changed', () => {
    const a: Snapshot = applyEvent(EMPTY_SNAPSHOT, event('acp.updated', { session: row() }));
    expect(a.acp).toEqual([row()]);
    expect(applyEvent(a, event('acp.updated', { session: row() }))).toBe(a);
    const b = applyEvent(a, event('acp.updated', { session: row({ needsInput: false }) }));
    expect(b.acp?.[0].needsInput).toBe(false);
    expect(applyEvent(b, event('acp.removed', { id: 'nope' }))).toBe(b);
    expect(applyEvent(b, event('acp.removed', { id: 's1' })).acp).toEqual([]);
    expect(applyEvent(b, event('acp.updated', null))).toBe(b);
  });

  it('names the session an event touched', () => {
    expect(touchedKey(event('acp.updated', { session: row() }))).toBe('acp:s1');
    expect(touchedKey(event('acp.removed', { id: 's1' }))).toBe('acp:s1');
    expect(touchedKey(event('acp.updated', {}))).toBeNull();
  });
});
