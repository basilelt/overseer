import { afterEach, describe, expect, it, vi } from 'vitest';

async function rendered(lastAssistantText: string, extra: { line?: object; activity?: object; git?: boolean; selected?: object | null; terms?: object[]; usage?: object; tasks?: object[]; acp?: object[] } = {}) {
  vi.resetModules();
  if (extra.usage) (await import('../../usage/store.svelte')).chipFeed.data = extra.usage as never;
  if (extra.acp) await (await import('../../acp/children.svelte')).refreshAcpKids(() => ({ acpSessions: async () => extra.acp as never }));
  const activity = { l1: { workLog: [], todos: [], editedFiles: [], needsInput: false, lastAssistantText, ...extra.activity } };
  const { app } = await import('../../state.svelte');
  app.data.activity = activity as never;
  app.data.terms = (extra.terms ?? []) as never;
  app.data.tasks = (extra.tasks ?? []) as never;
  app.data.lines = [{ line: { id: 'l1', agent: 'claude', state: 'active', ...extra.line }, project: 'p' }] as never;
  app.selectedKey = 'line:l1';
  app.panelGit = extra.git ?? false;
  vi.spyOn(app, 'selected', 'get').mockReturnValue((extra.selected === undefined ? { key: 'line:l1', lineId: 'l1', title: 'x' } : extra.selected) as never);
  const { render } = await import('svelte/server');
  const { default: SidePanel } = await import('./SidePanel.svelte');
  let html = render(SidePanel, { props: {} }).body;
  for (let prev = ''; prev !== html; ) {
    prev = html;
    html = html.replace(/<!--[\s\S]*?-->/g, '');
  }
  return html;
}

afterEach(() => vi.restoreAllMocks());

describe('SidePanel last message', () => {
  it('shows the last message without markdown code backticks', async () => {
    const html = await rendered('Run `pnpm test` then ``pnpm lint``');
    expect(html).toContain('Run pnpm test then pnpm lint');
    expect(html).not.toContain('`');
  });

  it('keeps pin in the panel and leaves pause, resume and close to the chat header', async () => {
    const html = await rendered('hello');
    expect(html).toContain('Pin');
    for (const label of ['Hold', 'Resume', 'Close line']) expect(html).not.toContain(label);
  });
});

describe('SidePanel outside a git repository', () => {
  it('shows the activity sections of a session whose folder is not a git repository', async () => {
    const html = await rendered('done', {
      line: { repo: 'unknown', cwd: '/home/u' },
      activity: {
        workLog: [{ kind: 'read', label: 'Read a.ts', state: 'done', at: '2026-01-01T00:00:00Z' }],
        todos: [{ text: 'step', state: 'completed' }],
        editedFiles: ['/home/u/a.ts'],
      },
    });
    expect(html).toContain('Last message');
    expect(html).toContain('Work log');
    expect(html).toContain('Todos');
    expect(html).toContain('Edited files');
    expect(html).toContain('Not a git repository');
    expect(html).not.toContain('No activity yet');
  });
});

describe('SidePanel cost', () => {
  const cost = {
    input: 10, cacheWrite: 2000, cacheRead: 500_000, output: 3000, cost: 1.234, partial: false,
    model: 'claude-opus-5-5', effort: 'high', pricesAsOf: '2026-11-11',
    models: [{ model: 'claude-opus-5-5', input: 10, cacheWrite: 2000, cacheRead: 500_000, output: 3000, cost: 1.234 }],
    switches: [],
  };

  it('shows the session cost with its model and effort, and a cost section', async () => {
    const html = await rendered('hello', { activity: { cost } });
    expect(html).toContain('≈$1.23 · claude-opus-5-5 · effort high');
    expect(html).toContain('data-sec="cost"');
    expect(html).toContain('cache read 500k');
  });

  it('says the model and effort once when the profile line would repeat them', async () => {
    const html = await rendered('hello', {
      activity: { cost },
      terms: [{ id: 't1', profile: { name: 'Max', model: 'opus', effort: 'high' } }],
      selected: { key: 'line:l1', lineId: 'l1', title: 'x', termId: 't1' },
    });
    expect(html.match(/effort high/g)).toHaveLength(1);
    expect(html).toMatch(/<p class="profile faint[^"]*" title="Profile">Max<\/p>/);
  });

  it('shows no cost when the transcript has no token counts', async () => {
    const html = await rendered('hello');
    expect(html).not.toContain('data-sec="cost"');
    expect(html).not.toContain('≈$');
  });
});

describe('SidePanel tabs', () => {
  const tab = (html: string, label: string) => html.match(new RegExp(`<button[^>]*role="tab"[^>]*aria-selected="(true|false)"[^>]*>(?:<svg[\\s\\S]*?</svg>)?${label}</button>`))?.[1];

  it('opens on the Activity tab with the Git tab next to it', async () => {
    const html = await rendered('hello');
    expect(tab(html, 'Activity')).toBe('true');
    expect(tab(html, 'Git')).toBe('false');
    expect(html).toContain('Last message');
  });

  it('swaps the session activity for source control on the Git tab', async () => {
    const html = await rendered('hello', { git: true });
    expect(tab(html, 'Activity')).toBe('false');
    expect(tab(html, 'Git')).toBe('true');
    expect(html).not.toContain('Last message');
    expect(html).not.toContain('Open review');
  });

  it('keeps both tabs when no session is selected', async () => {
    const html = await rendered('hello', { selected: null });
    expect(html).toContain('No session selected');
    expect(tab(html, 'Git')).toBe('false');
  });
});

describe('SidePanel plan limits', () => {
  it('shows the plan limit rows of the session agent under the header', async () => {
    const resetsAt = new Date(Date.now() + 3_600_000).toISOString();
    const usage = { agents: [{ agent: 'claude', today: {}, limits: { source: 'claude', windows: [{ key: 'wk', windowMinutes: 10080, usedPercent: 12, resetsAt, stale: false }], hit: null } }] };
    const html = await rendered('hello', { usage });
    expect(html).toContain('data-tour="plan-limits"');
    expect(html).toContain('Weekly');
    expect(html.indexOf('plan-limits')).toBeLessThan(html.indexOf('Last message'));
  });
});

describe('SidePanel delegations', () => {
  const task = (id: string, n: number, over: object = {}) => ({ id, number: n, title: `T${n}`, agent: 'codex', status: 'in_progress', origin: 'agent', parentId: 'own', createdAt: `2026-01-01T00:00:0${n}Z`, ...over });
  const own = { id: 'own', number: 1, title: 'Root', agent: 'claude', status: 'in_progress', origin: 'user', lineId: 'l1', createdAt: '2026-01-01T00:00:00Z' };

  it('lists what the session delegated with its status and total cost', async () => {
    const html = await rendered('hi', { tasks: [own, task('a', 2, { cost: { cost: 0.5, partial: false } }), task('b', 3, { status: 'completed', parentId: 'a', agent: 'gemini' })] });
    expect(html).toContain('Delegated');
    expect(html).toContain('1 active · ≈$0.50');
    expect(html).toContain('#2 T2');
    expect(html).toContain('#3 T3');
    expect(html).toContain('data-tour="delegations"');
  });

  it('lists an ACP session the task delegated like a task child and counts it as active', async () => {
    const acp = { id: 's1', agent: 'codex', name: 'Codex CLI', cwd: '/w', parent: 'own', state: 'busy', title: 'Fix the parser', createdAt: Date.parse('2026-01-01T00:00:05Z') };
    const html = await rendered('hi', { tasks: [own], acp: [acp, { ...acp, id: 's2', parent: 'elsewhere', title: 'Other' }] });
    expect(html).toContain('Fix the parser');
    expect(html).toContain('Running');
    expect(html).not.toContain('Other');
    expect(html).toContain('1 active');
  });

  it('falls back to the agent name for an untitled ACP session and shows its stopped state', async () => {
    const html = await rendered('hi', { tasks: [own], acp: [{ id: 's1', agent: 'gemini', name: 'Gemini CLI', cwd: '/w', parent: 'own', state: 'stopped' }] });
    expect(html).toContain('Gemini CLI');
    expect(html).toContain('Stopped');
    expect(html).toContain('>1<');
  });

  it('shows nothing when the session delegated nothing', async () => {
    const html = await rendered('hi', { tasks: [own, task('u', 2, { origin: 'user' })] });
    expect(html).not.toContain('data-sec="delegations"');
  });

  it('says who delegated a session started by another agent', async () => {
    const html = await rendered('hi', { tasks: [{ ...own, id: 'boss', number: 7, agent: 'claude', lineId: 'other' }, task('own', 2, { lineId: 'l1', parentId: 'boss' })] });
    expect(html).toContain('Delegated by task #7 (');
  });
});
