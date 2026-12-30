// @vitest-environment happy-dom
import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import SubagentCard from './SubagentCard.svelte';
import type { ChatTool } from '../../types';

vi.mock('../../state.svelte', () => ({ app: { api: {}, notify: () => {} } }));

const tool = (o: Partial<ChatTool> = {}): ChatTool => ({
  name: 'task', kind: 'task', label: 'Task', state: 'running', ...o,
  agent: { agentId: null, type: 'Explore', description: 'Map it', state: 'running', background: false, startedAt: null, endedAt: null, tokens: 0, toolCount: 0, lastActivity: null },
});

let comp: Record<string, unknown> | null = null;
afterEach(() => {
  if (comp) unmount(comp);
  comp = null;
  document.body.innerHTML = '';
});

function card(t: ChatTool) {
  comp = mount(SubagentCard, { target: document.body, props: { id: 'x', tool: t } });
  flushSync();
  const el = document.getElementById('agent-x')!;
  el.scrollIntoView = () => {};
  return el;
}

describe('SubagentCard reveal', () => {
  it('does not open a card that has nothing to show', async () => {
    const el = card(tool());
    el.dispatchEvent(new CustomEvent('reveal'));
    await Promise.resolve();
    flushSync();
    expect(el.classList.contains('open')).toBe(false);
    expect(el.textContent).not.toContain('Loading');
  });

  it('opens a card that has an output', async () => {
    const el = card(tool({ output: 'report' }));
    el.dispatchEvent(new CustomEvent('reveal'));
    await Promise.resolve();
    flushSync();
    expect(el.textContent).toContain('report');
  });
});
