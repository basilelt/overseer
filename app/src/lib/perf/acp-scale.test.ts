import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { AcpFeed, resetAcpFeeds } from '../acp/acp.svelte';
import { EMPTY_VIEW, reduce, type Stats } from '../acp/reduce';
import type { AcpEvent } from '../acp/types';
import { setPresence } from '../presence';

function flood(n: number): AcpEvent[] {
  const out: AcpEvent[] = [];
  let seq = 0;
  for (let i = 0; i < n; i++) {
    if (i % 50 === 0) out.push({ seq: ++seq, t: 'update', update: { sessionUpdate: 'tool_call', toolCallId: `c${i}`, title: 't', status: 'pending' } });
    else if (i % 50 === 1) out.push({ seq: ++seq, t: 'update', update: { sessionUpdate: 'tool_call_update', toolCallId: `c${i - 1}`, status: 'completed' } });
    else out.push({ seq: ++seq, t: 'update', update: { sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: 'word ' } } });
  }
  return out;
}

function cost(events: AcpEvent[], page = events.length) {
  const stats: Stats = { writes: 0 };
  let v = EMPTY_VIEW;
  for (let i = 0; i < events.length; i += page) v = reduce(v, events.slice(i, i + page), stats);
  return { stats, v };
}

describe('ACP reducer scaling', () => {
  it('does work linear in the number of events, and keeps one block per run of chunks', () => {
    const small = cost(flood(400));
    const big = cost(flood(4000));
    expect(big.stats.writes / small.stats.writes).toBeLessThan(10.5);
    expect(big.stats.writes / small.stats.writes).toBeGreaterThan(9.5);
    expect(big.v.blocks.length).toBe(small.v.blocks.length * 10);
  });

  it('writes the same however the events are paged', () => {
    const e = flood(2000);
    expect(cost(e, 500).stats.writes).toBeLessThanOrEqual(cost(e).stats.writes * 1.1);
  });

  it('writes one block for a stream of chunks, not one per chunk', () => {
    const e = Array.from({ length: 4000 }, (_, i): AcpEvent => ({ seq: i + 1, t: 'update', update: { sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: 'x' } } }));
    const { stats, v } = cost(e);
    expect(v.blocks).toHaveLength(1);
    expect(stats.writes).toBeLessThanOrEqual(4001);
  });
});

describe('ACP feed idle cost', () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => {
    resetAcpFeeds();
    setPresence({ visible: true, focused: true });
    vi.useRealTimers();
  });

  const client = () => ({
    acpSession: vi.fn(async () => ({ id: 's', agent: 'g', cwd: '/', state: 'stopped' as const })),
    acpEvents: vi.fn(async () => ({ events: [], next: 0, gap: false, state: 'stopped' as const, needsInput: false })),
    acpPrompt: vi.fn(),
    acpCancel: vi.fn(),
    acpStop: vi.fn(),
    acpResume: vi.fn(),
    acpAuthenticate: vi.fn(),
    acpConfig: vi.fn(),
    acpPermission: vi.fn(),
  });

  it('makes no request and sets no timer while the window is hidden', async () => {
    const c = client();
    setPresence({ visible: false });
    const f = new AcpFeed('s', () => c as never);
    f.attach();
    await vi.advanceTimersByTimeAsync(10 * 60_000);
    expect(c.acpEvents).not.toHaveBeenCalled();
    expect(c.acpSession).not.toHaveBeenCalled();
    expect(vi.getTimerCount()).toBe(0);
  });

  it('goes quiet on a stopped session: bounded requests, no timers, no requests later', async () => {
    const c = client();
    const f = new AcpFeed('s', () => c as never);
    f.attach();
    await vi.advanceTimersByTimeAsync(10_000);
    const n = c.acpEvents.mock.calls.length;
    expect(n).toBeLessThan(10);
    await vi.advanceTimersByTimeAsync(10 * 60_000);
    expect(c.acpEvents.mock.calls.length).toBe(n);
    expect(vi.getTimerCount()).toBe(0);
  });

  it('keeps at most one long poll in flight while the session is live', async () => {
    const c = client();
    c.acpSession.mockResolvedValue({ id: 's', agent: 'g', cwd: '/', state: 'ready' as never });
    c.acpEvents.mockImplementation(() => new Promise(() => {}));
    const f = new AcpFeed('s', () => c as never);
    f.attach();
    f.wake();
    f.wake();
    await vi.advanceTimersByTimeAsync(60_000);
    expect(c.acpEvents).toHaveBeenCalledTimes(1);
  });
});
