import { describe, expect, it } from 'vitest';
import { render } from 'svelte/server';
import type { ChatEntry } from '../../types';
import { deriveProgress } from '../../chat/progress';
import RunProgress from './RunProgress.svelte';

const e = (i: number, o: Partial<ChatEntry>): ChatEntry => ({ id: `e${i}`, seq: i, rev: 0, at: null, kind: 'tool', ...o });
const entries: ChatEntry[] = [
  e(1, { kind: 'todos', todos: [{ text: 'Read code', state: 'completed' }, { text: 'Edit middleware', state: 'in_progress' }, { text: 'Add tests', state: 'pending' }] }),
  e(2, { tool: { name: 'Edit', kind: 'edit', label: 'Edit session.rs', state: 'running' } }),
  e(3, { tool: { name: 'Task', kind: 'task', label: 'Task', state: 'running', agent: { agentId: 'a', type: 'Explore', description: 'Map tokens', state: 'running', background: false, startedAt: '2026-10-30T10:00:00Z', endedAt: null, tokens: 12_000, toolCount: 3, lastActivity: 'Grep refresh' } } }),
  e(4, { tool: { name: 'Task', kind: 'task', label: 'Task', state: 'failed', agent: { agentId: 'b', type: 'Plan', description: 'Review', state: 'failed', background: false, startedAt: null, endedAt: null, tokens: 0, toolCount: 0, lastActivity: null } } }),
];

const html = (open: boolean, list = entries) => render(RunProgress, { props: { progress: deriveProgress(list), agent: 'claude', model: 'opus', onreveal: () => {}, open } }).body;

describe('RunProgress', () => {
  it('collapsed shows the current step, the segment bar, agent count and tool', () => {
    const h = html(false);
    expect(h).toContain('Step 2/3');
    expect(h).toContain('Edit middleware');
    expect(h).toContain('1 agent running');
    expect(h).toContain('1 failed');
    expect(h).toContain('Edit session.rs');
    expect((h.match(/class="seg /g) ?? []).length).toBe(3);
    expect(h).not.toContain('Map tokens');
  });

  it('expanded lists the plan and every sub-agent with its activity', () => {
    const h = html(true);
    expect(h).toContain('opus');
    expect(h).toContain('Add tests');
    expect(h).toContain('Map tokens');
    expect(h).toContain('Grep refresh');
    expect(h).toContain('Show Plan in the conversation');
  });

  it('without a plan shows a plain working label and no bar', () => {
    const h = html(false, entries.slice(2));
    expect(h).toContain('Working');
    expect(h).not.toContain('class="seg ');
  });
});
