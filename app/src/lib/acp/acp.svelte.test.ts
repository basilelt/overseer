import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { DaemonError } from '../daemon/client';
import { setPresence } from '../presence';
import { BACKOFF_MS, AcpFeed, WAIT_MS, acpFeed, acpFeedCount, forgetAcpFeed, MAX_FEEDS, needsSession, resetAcpFeeds, STREAM_PAUSE_MS } from './acp.svelte';
import { daemonErrorText as message } from '../error-text';
import { acpTitles } from './titles.svelte';
import { ensureAcpTitles, resetAcpTitles, resetTitlesLoader, TITLES_COOLDOWN_MS, titleOf } from './titles-load';
import type { AcpEvent, AcpEventsPage, AcpSession, AcpState } from './types';

const session = (state: AcpState = 'ready', extra: Partial<AcpSession> = {}): AcpSession => ({ id: 's1', agent: 'goose', name: 'Goose', cwd: '/w', state, ...extra });
const page = (events: AcpEvent[], state: AcpState = 'ready', over: Partial<AcpEventsPage> = {}): AcpEventsPage => ({ events, next: events.at(-1)?.seq ?? 0, gap: false, state, needsInput: false, ...over });
const chunk = (seq: number, text: string): AcpEvent => ({ seq, t: 'update', update: { sessionUpdate: 'agent_message_chunk', content: { type: 'text', text } } });

function fake() {
  const api = {
    acpSession: vi.fn(async () => session()),
    acpEvents: vi.fn(async (_id: string, _after: number, _wait: number) => page([])),
    acpPrompt: vi.fn(async () => ({ turn: 1 })),
    acpCancel: vi.fn(async () => ({ ok: true as const, cancelling: true })),
    acpStop: vi.fn(async () => ({ ok: true as const })),
    acpResume: vi.fn(async () => session()),
    acpAuthenticate: vi.fn(async () => ({})),
    acpConfig: vi.fn(async () => ({ ok: true as const })),
    acpPermission: vi.fn(async () => ({})),
  };
  return api;
}

beforeEach(() => {
  vi.useFakeTimers();
  setPresence({ visible: true, focused: true });
});
afterEach(() => {
  resetAcpFeeds();
  resetAcpTitles();
  resetTitlesLoader();
  setPresence({ visible: true, focused: true });
  vi.useRealTimers();
});

describe('acp feed while a reply streams', () => {
  it('pauses between two pages, but not when the agent asks something', async () => {
    const api = fake();
    let seq = 0;
    let needsInput = false;
    api.acpEvents.mockImplementation(async () => page([chunk(++seq, 'x')], 'busy', { needsInput }));
    const f = new AcpFeed('s1', () => api as never);
    f.attach();
    await vi.advanceTimersByTimeAsync(0);
    expect(api.acpEvents).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(STREAM_PAUSE_MS - 1);
    expect(api.acpEvents).toHaveBeenCalledTimes(1);
    needsInput = true;
    api.acpEvents.mockImplementationOnce(async () => page([chunk(++seq, 'x')], 'busy', { needsInput }));
    api.acpEvents.mockImplementation(() => new Promise(() => {}));
    await vi.advanceTimersByTimeAsync(1);
    expect(api.acpEvents).toHaveBeenCalledTimes(3);
  });
});

describe('acp feed', () => {
  it('loads history without waiting, then long-polls from the cursor', async () => {
    const api = fake();
    api.acpEvents.mockResolvedValueOnce(page([chunk(1, 'a'), chunk(2, 'b')]));
    api.acpEvents.mockImplementation(() => new Promise(() => {}));
    const f = new AcpFeed('s1', () => api as never);
    f.attach();
    await vi.advanceTimersByTimeAsync(0);
    expect(api.acpEvents.mock.calls[0]).toEqual(['s1', 0, 0]);
    expect(api.acpEvents.mock.calls[1]).toEqual(['s1', 2, WAIT_MS]);
    expect(f.loaded).toBe(true);
    expect(f.view.blocks).toHaveLength(1);
    expect(api.acpSession).toHaveBeenCalledTimes(1);
    expect(f.session?.state).toBe('ready');
  });

  it('does not poll while the page is hidden and catches up when it shows again', async () => {
    const api = fake();
    api.acpEvents.mockImplementation(() => new Promise((r) => setTimeout(() => r(page([])), 100)));
    const f = new AcpFeed('s1', () => api as never);
    setPresence({ visible: false });
    f.attach();
    await vi.advanceTimersByTimeAsync(1000);
    expect(api.acpEvents).not.toHaveBeenCalled();
    setPresence({ visible: true });
    await vi.advanceTimersByTimeAsync(0);
    expect(api.acpEvents).toHaveBeenCalledTimes(1);
  });

  it('is synced only while the loop runs and restarts the activity clock after it stopped', async () => {
    const api = fake();
    api.acpEvents.mockResolvedValueOnce(page([chunk(1, 'a')]));
    api.acpEvents.mockImplementation(() => new Promise((r) => setTimeout(() => r(page([])), 100)));
    const f = new AcpFeed('s1', () => api as never);
    expect(f.synced).toBe(false);
    f.attach();
    await vi.advanceTimersByTimeAsync(0);
    expect(f.synced).toBe(true);
    f.pause();
    expect(f.synced).toBe(true);
    setPresence({ visible: false });
    await vi.advanceTimersByTimeAsync(500);
    expect(f.synced).toBe(false);
    vi.setSystemTime(Date.now() + 600_000);
    setPresence({ visible: true });
    await vi.advanceTimersByTimeAsync(150);
    expect(f.synced).toBe(true);
    expect(Math.abs(f.activityAt - Date.now())).toBeLessThan(1000);
  });

  it('stops after the in-flight request when hidden and schedules no timers', async () => {
    const api = fake();
    api.acpEvents.mockImplementation(() => new Promise((r) => setTimeout(() => r(page([])), 50)));
    const f = new AcpFeed('s1', () => api as never);
    f.attach();
    await vi.advanceTimersByTimeAsync(0);
    setPresence({ visible: false });
    await vi.advanceTimersByTimeAsync(10_000);
    expect(api.acpEvents).toHaveBeenCalledTimes(1);
    expect(vi.getTimerCount()).toBe(0);
  });

  it('stops polling a stopped session once drained, and wakes on resume', async () => {
    const api = fake();
    api.acpSession.mockResolvedValue(session('stopped'));
    api.acpEvents.mockResolvedValue(page([], 'stopped'));
    const f = new AcpFeed('s1', () => api as never);
    f.attach();
    await vi.advanceTimersByTimeAsync(5000);
    const n = api.acpEvents.mock.calls.length;
    expect(n).toBeGreaterThan(0);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(api.acpEvents.mock.calls.length).toBe(n);
    expect(vi.getTimerCount()).toBe(0);
    api.acpSession.mockResolvedValue(session('starting'));
    await f.resume();
    expect(api.acpResume).toHaveBeenCalledWith('s1');
    await vi.advanceTimersByTimeAsync(0);
    expect(api.acpEvents.mock.calls.length).toBeGreaterThan(n);
  });

  it('backs off while the daemon is down and recovers on wake', async () => {
    const api = fake();
    api.acpEvents.mockRejectedValue(new DaemonError(503, 'down'));
    const f = new AcpFeed('s1', () => api as never);
    f.attach();
    await vi.advanceTimersByTimeAsync(0);
    expect(f.offline).toBe(true);
    expect(f.failure).toBe('down');
    await vi.advanceTimersByTimeAsync(BACKOFF_MS[0]);
    expect(api.acpEvents).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(BACKOFF_MS[1] - 1);
    expect(api.acpEvents).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(1);
    expect(api.acpEvents).toHaveBeenCalledTimes(3);
    api.acpEvents.mockImplementation(() => new Promise(() => {}));
    f.wake();
    await vi.advanceTimersByTimeAsync(0);
    expect(api.acpEvents).toHaveBeenCalledTimes(4);
    api.acpEvents.mockResolvedValueOnce(page([chunk(1, 'x')]));
  });

  it('clears the offline flag after a good answer', async () => {
    const api = fake();
    api.acpEvents.mockRejectedValueOnce(new Error('x'));
    api.acpEvents.mockResolvedValueOnce(page([]));
    api.acpEvents.mockImplementation(() => new Promise(() => {}));
    const f = new AcpFeed('s1', () => api as never);
    f.attach();
    await vi.advanceTimersByTimeAsync(0);
    expect(f.offline).toBe(true);
    await vi.advanceTimersByTimeAsync(BACKOFF_MS[0]);
    expect(f.offline).toBe(false);
    expect(f.failure).toBeNull();
  });

  it('marks the session gone on 404', async () => {
    const api = fake();
    api.acpEvents.mockRejectedValue(new DaemonError(404, 'no ACP session s1'));
    const f = new AcpFeed('s1', () => api as never);
    f.attach();
    await vi.advanceTimersByTimeAsync(0);
    expect(f.gone).toBe(true);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(api.acpEvents).toHaveBeenCalledTimes(1);
  });

  it('refetches from the start after a gap', async () => {
    const api = fake();
    api.acpEvents.mockResolvedValueOnce(page([chunk(5, 'a')]));
    api.acpEvents.mockResolvedValueOnce(page([], 'ready', { gap: true }));
    api.acpEvents.mockResolvedValueOnce(page([chunk(3, 'x'), chunk(4, 'y')]));
    api.acpEvents.mockImplementation(() => new Promise(() => {}));
    const f = new AcpFeed('s1', () => api as never);
    f.attach();
    await vi.advanceTimersByTimeAsync(0);
    expect(api.acpEvents.mock.calls[2]).toEqual(['s1', 0, 0]);
    expect((f.view.blocks[0] as { text: string }).text).toBe('xy');
  });

  it('refreshes the session when state or metadata events arrive', async () => {
    const api = fake();
    api.acpEvents.mockResolvedValueOnce(page([chunk(1, 'a')]));
    api.acpEvents.mockResolvedValueOnce(page([{ seq: 2, t: 'turn_end', stopReason: 'end_turn', text: '' }]));
    api.acpEvents.mockImplementation(() => new Promise(() => {}));
    const f = new AcpFeed('s1', () => api as never);
    f.attach();
    await vi.advanceTimersByTimeAsync(0);
    expect(api.acpSession).toHaveBeenCalledTimes(2);
    expect(acpTitles.get('s1')).toBe('Goose');
  });

  it('sends, cancels, stops, authenticates, sets the mode and answers through the api', async () => {
    const api = fake();
    api.acpEvents.mockImplementation(() => new Promise(() => {}));
    const f = new AcpFeed('s1', () => api as never);
    f.attach();
    await vi.advanceTimersByTimeAsync(0);
    await f.send('hi');
    await f.cancel();
    await f.stop();
    await f.authenticate('key');
    await f.setMode('plan');
    await f.answer('p1', 'allow');
    await f.answer('p2', null);
    expect(api.acpPrompt).toHaveBeenCalledWith('s1', 'hi');
    expect(api.acpAuthenticate).toHaveBeenCalledWith('s1', 'key');
    expect(api.acpConfig).toHaveBeenCalledWith('s1', { modeId: 'plan' });
    expect(api.acpPermission.mock.calls).toEqual([['s1', 'p1', { optionId: 'allow' }], ['s1', 'p2', { cancelled: true }]]);
  });

  it('surfaces action errors and still refreshes', async () => {
    const api = fake();
    api.acpEvents.mockImplementation(() => new Promise(() => {}));
    api.acpPrompt.mockRejectedValue(new DaemonError(409, 'busy', { error: 'the agent is already working on a prompt' }));
    const f = new AcpFeed('s1', () => api as never);
    f.attach();
    await vi.advanceTimersByTimeAsync(0);
    const before = api.acpSession.mock.calls.length;
    await expect(f.send('x')).rejects.toThrow('busy');
    expect(api.acpSession.mock.calls.length).toBeGreaterThan(before);
  });

  it('fails an action when there is no client', async () => {
    const f = new AcpFeed('s1', () => null);
    await expect(f.send('x')).rejects.toThrow('not connected');
  });

  it('reports offline when no client exists and keeps no timers', async () => {
    const f = new AcpFeed('s1', () => null);
    f.attach();
    await vi.advanceTimersByTimeAsync(5000);
    expect(f.offline).toBe(true);
    expect(vi.getTimerCount()).toBe(0);
  });

  it('detaching stops the loop and is idempotent', async () => {
    const api = fake();
    api.acpEvents.mockImplementation(() => new Promise((r) => setTimeout(() => r(page([])), 10)));
    const f = new AcpFeed('s1', () => api as never);
    const off = f.attach();
    await vi.advanceTimersByTimeAsync(0);
    off();
    off();
    await vi.advanceTimersByTimeAsync(10_000);
    expect(api.acpEvents).toHaveBeenCalledTimes(1);
    expect(f.attached).toBe(false);
  });

  it('keeps polling after a permission is pending and exposes needsInput through refresh', async () => {
    const api = fake();
    api.acpEvents.mockResolvedValueOnce(page([{ seq: 1, t: 'permission', reqId: 'p1', options: [] }], 'busy', { needsInput: true }));
    api.acpEvents.mockImplementation(() => new Promise(() => {}));
    api.acpSession.mockResolvedValue(session('busy', { needsInput: true }));
    const f = new AcpFeed('s1', () => api as never);
    f.attach();
    await vi.advanceTimersByTimeAsync(0);
    expect(f.session?.needsInput).toBe(true);
    expect(api.acpEvents).toHaveBeenCalledTimes(2);
  });
});

describe('acp feed registry', () => {
  it('reuses a feed per session and evicts the oldest idle ones', () => {
    const a = acpFeed('a', () => null);
    expect(acpFeed('a', () => null)).toBe(a);
    for (let i = 0; i < MAX_FEEDS + 3; i++) acpFeed(`x${i}`, () => null);
    expect(acpFeedCount()).toBe(MAX_FEEDS);
    expect(acpFeed('a', () => null)).not.toBe(a);
  });

  it('never evicts an attached feed and forgets on delete', () => {
    const a = acpFeed('a', () => null);
    a.attach();
    for (let i = 0; i < MAX_FEEDS + 3; i++) acpFeed(`x${i}`, () => null);
    expect(acpFeed('a', () => null)).toBe(a);
    forgetAcpFeed('a');
    expect(acpFeed('a', () => null)).not.toBe(a);
  });
});

describe('acp helpers', () => {
  it('prefers the body error in messages', () => {
    expect(message(new DaemonError(409, 'x', { error: 'real' }))).toBe('real');
    expect(message(new Error('plain'))).toBe('plain');
  });

  it('names a session by title, then agent name, then id', () => {
    expect(titleOf({ title: ' T ', name: 'N', agent: 'a' })).toBe('T');
    expect(titleOf({ title: null, name: 'N', agent: 'a' })).toBe('N');
    expect(titleOf({ title: null, name: null, agent: 'a' })).toBe('a');
  });

  it('refreshes the session only when something visible changed', () => {
    const s = session('ready');
    expect(needsSession(page([chunk(1, 'a')]), s)).toBe(false);
    expect(needsSession(page([chunk(1, 'a')], 'busy'), s)).toBe(true);
    expect(needsSession(page([], 'ready', { needsInput: true }), s)).toBe(true);
    expect(needsSession(page([{ seq: 1, t: 'state', state: 'ready' }]), s)).toBe(true);
    expect(needsSession(page([{ seq: 1, t: 'update', update: { sessionUpdate: 'current_mode_update' } }]), s)).toBe(true);
    expect(needsSession(page([]), null)).toBe(true);
  });

  it('loads session titles once per cooldown', async () => {
    const api = { acpSessions: vi.fn(async () => [session('ready', { id: 'a', title: 'A' })]) };
    let now = 0;
    ensureAcpTitles(() => api, () => now);
    ensureAcpTitles(() => api, () => now);
    await vi.advanceTimersByTimeAsync(0);
    expect(api.acpSessions).toHaveBeenCalledTimes(1);
    expect(acpTitles.get('a')).toBe('A');
    now = TITLES_COOLDOWN_MS + 1;
    ensureAcpTitles(() => api, () => now);
    expect(api.acpSessions).toHaveBeenCalledTimes(2);
    ensureAcpTitles(null);
    ensureAcpTitles(() => null);
  });
});
