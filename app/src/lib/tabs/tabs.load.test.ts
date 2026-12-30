import { describe, expect, it } from 'vitest';
import { TAB_KINDS, endsSession, endTarget, exitedTerm, type TabKind } from './tabs';
import type { SidebarItem } from '../session/grouping';
import type { Term } from '../types';

describe('lazy tab kinds', () => {
  it.each(['review', 'graph', 'worktrees', 'system', 'usage', 'prs', 'acp'] as TabKind[])('%s loads a component only when asked', async (kind) => {
    const def = TAB_KINDS[kind]!;
    expect(def.prefix.endsWith(':')).toBe(true);
    const comp = await def.load!();
    expect(typeof comp).toBe('function');
  }, 30_000);

  it('has nothing to load for the browser tab, which the native webview draws', () => {
    expect(TAB_KINDS.browser?.load).toBeUndefined();
  });
});

describe('ending a session', () => {
  const item = (over: Partial<SidebarItem>) => ({ key: 'k', ...over }) as SidebarItem;
  const term = (id: string, exited: boolean) => ({ id, exited }) as Term;

  it('targets the agent line first, then a bare terminal, and nothing for other tabs', () => {
    expect(endTarget('line:1', [item({ key: 'line:1', lineId: 'L' })])).toEqual({ line: 'L' });
    expect(endTarget('term:9', [item({ key: 'term:9', termId: '9' })])).toEqual({ term: '9' });
    expect(endTarget('browser:x', [item({ key: 'browser:x', termId: '9' })])).toBeNull();
    expect(endTarget('gone', [])).toBeNull();
  });

  it('finds the exited terminal behind a term tab', () => {
    expect(exitedTerm('term:9', [term('9', true)])).toBe('9');
    expect(exitedTerm('term:9', [term('9', false)])).toBeNull();
    expect(exitedTerm('line:9', [term('9', true)])).toBeNull();
  });

  it('only ends a session that is still running', () => {
    const items = [item({ key: 'term:9', termId: '9' })];
    expect(endsSession('term:9', items, [term('9', false)])).toBe(true);
    expect(endsSession('term:9', items, [term('9', true)])).toBe(false);
    expect(endsSession('term:8', items, [])).toBe(false);
  });
});
