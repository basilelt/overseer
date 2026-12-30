// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import AcpTab from './AcpTab.svelte';
import { acpFeed, resetAcpFeeds } from './acp.svelte';
import { EMPTY_VIEW, reduce } from './reduce';
import { setPresence } from '../presence';
import type { AcpEvent, AcpSession } from './types';

vi.mock('../state.svelte', () => ({ app: { api: null, client: null, data: { tasks: [] }, conn: { phase: 'open' }, notify: () => {}, notice: () => {} } }));

const tab = { key: 'acp:s1', kind: 'acp', arg: 's1' } as never;
const session: AcpSession = { id: 's1', agent: 'goose', name: 'Goose', cwd: '/w', state: 'busy' };
const prompt = { seq: 1, t: 'prompt', turn: 1, content: [{ type: 'text', text: 'go' }] } as AcpEvent;

let comp: Record<string, unknown> | null = null;

function open(state: Partial<AcpSession> = {}, events: AcpEvent[] = [prompt], over: { offline?: boolean; focused?: boolean } = {}) {
  const f = acpFeed('s1', () => ({ acpEvents: () => new Promise(() => {}), acpSession: () => new Promise(() => {}) }) as never);
  f.session = { ...session, ...state };
  f.view = reduce(EMPTY_VIEW, events);
  f.loaded = true;
  f.activityAt = Date.now();
  f.synced = true;
  f.offline = !!over.offline;
  comp = mount(AcpTab, { target: document.body, props: { tabKey: 'acp:s1', tab, focused: over.focused ?? true } });
  flushSync();
  return f;
}

beforeEach(() => vi.useFakeTimers());
afterEach(() => {
  if (comp) unmount(comp);
  comp = null;
  document.body.innerHTML = '';
  resetAcpFeeds();
  setPresence({ visible: true, focused: true });
  vi.useRealTimers();
});

describe('ACP silence hint', () => {
  it('says nothing before 30 s and shows the hint after', () => {
    open();
    vi.advanceTimersByTime(29_000);
    flushSync();
    expect(document.body.textContent).not.toContain('No response from the agent');
    vi.advanceTimersByTime(1_000);
    flushSync();
    expect(document.body.textContent).toContain('No response from the agent for 30 s');
  });

  it('restarts the wait and hides the hint when the agent speaks again', () => {
    const f = open();
    vi.advanceTimersByTime(31_000);
    flushSync();
    f.activityAt = Date.now();
    flushSync();
    expect(document.body.textContent).not.toContain('No response from the agent');
    vi.advanceTimersByTime(29_000);
    flushSync();
    expect(document.body.textContent).not.toContain('No response from the agent');
  });

  const quiet = () => {
    vi.advanceTimersByTime(10 * 60_000);
    flushSync();
    expect(document.body.textContent).not.toContain('No response from the agent');
  };

  it('shows no hint while a permission card waits for the user', () => {
    open({ needsInput: true }, [prompt, { seq: 2, t: 'permission', reqId: 'p1', toolCall: { toolCallId: 'c', title: 'Edit' }, options: [{ optionId: 'a', name: 'Allow', kind: 'allow_once' }] } as AcpEvent]);
    quiet();
  });

  it('shows no hint in a tab that is not focused', () => {
    open({}, [prompt], { focused: false });
    quiet();
  });

  it('shows no hint while the daemon is unreachable', () => {
    open({}, [prompt], { offline: true });
    quiet();
  });

  it('does not arm until the feed caught up after being paused, then waits a fresh 30 s', () => {
    const f = open();
    f.synced = false;
    f.activityAt = Date.now() - 600_000;
    flushSync();
    quiet();
    f.activityAt = Date.now();
    f.synced = true;
    flushSync();
    vi.advanceTimersByTime(29_000);
    flushSync();
    expect(document.body.textContent).not.toContain('No response from the agent');
    vi.advanceTimersByTime(1_000);
    flushSync();
    expect(document.body.textContent).toContain('No response from the agent for 30 s');
  });

  it('shows no hint on an idle session however long it stays quiet', () => {
    open({ state: 'ready' }, []);
    vi.advanceTimersByTime(10 * 60_000);
    flushSync();
    expect(document.body.textContent).not.toContain('No response from the agent');
  });

  it('arms no timer while the window is hidden and none after the tab is closed', () => {
    setPresence({ visible: false });
    open();
    vi.advanceTimersByTime(60_000);
    flushSync();
    expect(document.body.textContent).not.toContain('No response from the agent');
    unmount(comp!);
    comp = null;
    expect(vi.getTimerCount()).toBe(0);
  });
});
