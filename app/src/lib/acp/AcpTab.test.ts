import { afterEach, beforeAll, describe, expect, it } from 'vitest';
import { render } from 'svelte/server';
import type { Component } from 'svelte';
import { acpFeed, resetAcpFeeds } from './acp.svelte';
import { reduce, EMPTY_VIEW } from './reduce';
import type { AcpEvent, AcpSession } from './types';
import type { TabInfo } from '../tabs/tabs';

let AcpTab: Component<{ tabKey: string; tab: TabInfo; focused: boolean }>;

beforeAll(async () => {
  AcpTab = (await import('./AcpTab.svelte')).default as never;
}, 60_000);
afterEach(resetAcpFeeds);

const tab: TabInfo = { key: 'acp:s1', kind: 'acp', arg: 's1' };
const base: AcpSession = { id: 's1', agent: 'goose', name: 'Goose', cwd: '/w', state: 'ready' };

function show(session: Partial<AcpSession> | null, events: AcpEvent[] = [], flags: { offline?: boolean; gone?: boolean } = {}, phone = false) {
  const f = acpFeed('s1', () => null);
  f.session = session ? { ...base, ...session } : null;
  f.view = reduce(EMPTY_VIEW, events);
  f.loaded = true;
  f.offline = !!flags.offline;
  f.gone = !!flags.gone;
  return render(AcpTab, { props: { tabKey: tab.key, tab, focused: true } }).body + (phone ? '' : '');
}
const ev = (seq: number, e: Partial<AcpEvent>): AcpEvent => ({ seq, t: 'notice', ...e }) as AcpEvent;

describe('ACP tab', () => {
  it('shows the conversation, tool rows and a send button', () => {
    const h = show({}, [
      ev(1, { t: 'prompt', turn: 1, content: [{ type: 'text', text: 'run it' }] }),
      ev(2, { t: 'update', update: { sessionUpdate: 'tool_call', toolCallId: 'c', title: 'Run ls', kind: 'execute', status: 'completed' } }),
      ev(3, { t: 'update', update: { sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: 'all done' } } }),
      ev(4, { t: 'turn_end', turn: 1, stopReason: 'end_turn' }),
    ]);
    expect(h).toContain('run it');
    expect(h).toContain('Run ls');
    expect(h).toContain('all done');
    expect(h).toContain('aria-label="Send"');
    expect(h).toContain('Message the agent');
  });

  it('docks a pending permission with its options and says the agent waits for you', () => {
    const h = show({ state: 'busy', needsInput: true }, [ev(1, { t: 'permission', reqId: 'p1', toolCall: { toolCallId: 'c', title: 'Edit file' }, options: [{ optionId: 'allow', name: 'Allow', kind: 'allow_once' }, { optionId: 'deny', name: 'Deny', kind: 'reject_once' }] })]);
    expect(h).toContain('data-option="allow"');
    expect(h).toContain('data-option="deny"');
    expect(h).toContain('Waiting for you');
  });

  it('lets you answer an agent that asks while it starts', () => {
    const asks = [ev(1, { t: 'state', state: 'starting' }), ev(2, { t: 'permission', reqId: 'p1', toolCall: { toolCallId: 'c', title: 'Trust this folder' }, options: [{ optionId: 'allow', name: 'Allow', kind: 'allow_once' }] })];
    expect(show({ state: 'starting', needsInput: true }, asks)).toContain('data-option="allow"');
    expect(show({ state: 'auth_required', needsInput: true }, asks)).toContain('data-option="allow"');
    expect(show({ state: 'failed' }, asks)).not.toContain('data-option="allow"');
  });

  it('swaps send for stop while a turn is running', () => {
    const h = show({ state: 'busy' }, [ev(1, { t: 'prompt', turn: 1, content: [{ type: 'text', text: 'x' }] })]);
    expect(h).toContain('aria-label="Stop the current turn"');
    expect(h).not.toContain('aria-label="Send"');
  });

  it('offers Resume on a stopped session and keeps the history', () => {
    const h = show({ state: 'stopped' }, [ev(1, { t: 'prompt', turn: 1, content: [{ type: 'text', text: 'old' }] })]);
    expect(h).toContain('This session is stopped');
    expect(h).toContain('Resume');
    expect(h).toContain('old');
  });

  it('drops the permission card and the stop button of a turn the daemon crash left unfinished', () => {
    const h = show({ state: 'stopped' }, [
      ev(1, { t: 'prompt', turn: 1, content: [{ type: 'text', text: 'perm' }] }),
      ev(2, { t: 'permission', reqId: 'p1', toolCall: { toolCallId: 'c', title: 'Edit file' }, options: [{ optionId: 'allow', name: 'Allow', kind: 'allow_once' }] }),
    ]);
    expect(h).not.toContain('data-option="allow"');
    expect(h).not.toContain('Waiting for you');
    expect(h).not.toContain('aria-label="Stop the current turn"');
    expect(h).toContain('aria-label="Send"');
  });

  it('shows the error and the agent output tail of a failed start', () => {
    const h = show({ state: 'failed', error: 'the agent exited during startup', stderr: ['boom line'] });
    expect(h).toContain('the agent exited during startup');
    expect(h).toContain('boom line');
    expect(h).toContain('Resume');
    expect(h).toContain('disabled');
  });

  it('shows one button per auth method', () => {
    const h = show({ state: 'auth_required', authMethods: [{ id: 'a', name: 'Sign in A' }, { id: 'b', name: 'Use key B' }] });
    expect(h).toContain('Sign in A');
    expect(h).toContain('Use key B');
    expect(h).toContain('needs you to sign in');
  });

  it('lists the modes when there are several', () => {
    const h = show({ modes: { currentModeId: 'default', availableModes: [{ id: 'default', name: 'Default' }, { id: 'plan', name: 'Plan mode' }] } });
    expect(h).toContain('Plan mode');
    expect(show({ modes: { currentModeId: 'default', availableModes: [{ id: 'default', name: 'Default' }] } })).not.toContain('<select');
  });

  const plan = ev(2, { t: 'update', update: { sessionUpdate: 'plan', entries: [{ content: 'one', status: 'completed', priority: 'low' }, { content: 'two', status: 'in_progress', priority: 'high' }] } });
  const go = ev(1, { t: 'prompt', turn: 1, content: [{ type: 'text', text: 'go' }] });

  it('shows the run strip with the plan, like a Claude session, while a turn runs', () => {
    const h = show({ state: 'busy', agentInfo: { name: 'OpenCode' } }, [go, plan]);
    expect(h).toContain('Run progress');
    expect(h).toContain('Step 2/2');
    expect(h).toContain('two');
    expect(h).toContain('data-tour="run-progress"');
  });

  it('lists the sessions and tasks this session delegated in the strip', async () => {
    const { app } = await import('../state.svelte');
    const { refreshAcpKids, resetAcpKids } = await import('./children.svelte');
    app.data.tasks = [{ id: 't1', number: 4, title: 'Write docs', agent: 'gemini', status: 'in_progress', origin: 'agent', parentId: 's1', createdAt: '2026-01-01T00:00:00Z' }] as never;
    await refreshAcpKids(() => ({ acpSessions: async () => [{ id: 'k1', agent: 'codex', cwd: '/w', state: 'busy', parent: 's1', title: 'Fix parser' }, { id: 'k2', agent: 'codex', cwd: '/w', state: 'busy', parent: 'other', title: 'Foreign' }] }));
    const h = show({ state: 'busy' }, [go]);
    resetAcpKids();
    app.data.tasks = [];
    expect(h).toContain('2 agents running');
  });

  it('hides the strip when the agent is idle', () => {
    expect(show({}, [go, plan, ev(3, { t: 'turn_end', turn: 1, stopReason: 'end_turn' })])).not.toContain('Run progress');
  });

  it('says so when the daemon is unreachable or the session is gone', () => {
    expect(show({}, [], { offline: true })).toContain('The daemon is unreachable');
    const g = show({}, [], { gone: true });
    expect(g).toContain('no longer exists');
    expect(g).not.toContain('Message the agent');
    expect(g).not.toContain('class="head');
  });

  it('marks a sign-in as waiting for the user, as the tab and the sidebar do', () => {
    expect(show({ state: 'auth_required' })).toMatch(/class="state input[^"]*" title="Sign-in required"/);
  });

  it('describes abnormal turn ends', () => {
    const h = show({}, [ev(1, { t: 'turn_end', stopReason: 'cancelled' }), ev(2, { t: 'turn_end', stopReason: 'error', error: 'boom' })]);
    expect(h).toContain('Cancelled');
    expect(h).toContain('The turn failed: boom');
  });
});
