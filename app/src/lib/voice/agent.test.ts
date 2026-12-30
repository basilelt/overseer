import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { BroadcastRequest, ChatEntry, ChatPage } from '../types';
import { awaitReply, sendTo, type AgentPort } from './agent';
import { NoSession } from './core';

const entry = (seq: number, kind: ChatEntry['kind'], text = ''): ChatEntry => ({ id: `e${seq}`, seq, rev: 1, at: null, kind, text });
const page = (cursor: number, entries: ChatEntry[] = []): ChatPage => ({ lineId: 'l1', agent: 'claude', cursor, reset: false, more: false, model: null, entries });

function port(over: Partial<AgentPort> = {}) {
  let wake: () => void = () => {};
  const p: AgentPort & { fire(): void; sent: BroadcastRequest[] } = {
    sent: [],
    selectedLine: () => 'l1',
    state: () => ({ busy: false, needsInput: false }),
    broadcast: vi.fn(async (r: BroadcastRequest) => {
      p.sent.push(r);
      return { id: 'b', results: [{ target: 'l1', result: 'sent' }] } as never;
    }),
    chat: vi.fn(async () => page(5)),
    onActivity: (fn) => {
      wake = fn;
      return () => (wake = () => {});
    },
    fire: () => wake(),
    ...over,
  };
  return p;
}

describe('sendTo', () => {
  it('sends to an idle session and returns the chat cursor before the message', async () => {
    const p = port();
    expect(await sendTo(p, ' fix it ')).toEqual({ lineId: 'l1', cursor: 5, text: 'fix it', queued: false });
    expect(p.sent[0]).toMatchObject({ text: 'fix it', lineIds: ['l1'], onlyIdle: true, queue: false });
  });

  it('queues the message behind a busy agent', async () => {
    const p = port({ state: () => ({ busy: true, needsInput: false }) });
    await sendTo(p, 'next');
    expect(p.sent[0]).toMatchObject({ onlyIdle: true, queue: true });
  });

  it('sends even when the session has no transcript yet', async () => {
    const p = port({ chat: vi.fn().mockRejectedValue(Object.assign(new Error('no transcript'), { status: 409 })) });
    expect(await sendTo(p, 'hi')).toEqual({ lineId: 'l1', cursor: 0, text: 'hi', queued: false });
    expect(p.sent).toHaveLength(1);
  });

  it('fails without a session or when the session is gone', async () => {
    await expect(sendTo(port({ selectedLine: () => null }), 'x')).rejects.toBeInstanceOf(NoSession);
    await expect(sendTo(port({ state: () => null }), 'x')).rejects.toBeInstanceOf(NoSession);
  });

  it('surfaces a refused or skipped send and an empty message', async () => {
    const skipped = port({ broadcast: vi.fn(async () => ({ id: 'b', results: [{ target: 'l1', result: 'skipped', reason: 'busy' }] }) as never) });
    await expect(sendTo(skipped, 'x')).rejects.toThrow('busy');
    const refused = port({ broadcast: vi.fn(async () => ({ id: 'b', results: [{ target: 'l1', result: 'refused', reason: 'held' }] }) as never) });
    await expect(sendTo(refused, 'x')).rejects.toThrow('held');
    await expect(sendTo(port(), '  ')).rejects.toThrow('nothing to send');
    await expect(sendTo(port({ chat: vi.fn().mockRejectedValue(new Error('daemon down')) }), 'x')).rejects.toThrow('daemon down');
  });
});

describe('awaitReply', () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it('resolves with the last assistant text once the agent is idle', async () => {
    const p = port();
    let busy = true;
    p.state = () => ({ busy, needsInput: false });
    const chat = vi.fn(async () => page(8, [entry(6, 'user', 'go'), entry(7, 'assistant', 'working'), entry(8, 'assistant', 'Done, all green.')]));
    p.chat = chat;
    const r = awaitReply(p, { lineId: 'l1', cursor: 5 }, new AbortController().signal);
    await vi.advanceTimersByTimeAsync(2000);
    expect(chat).not.toHaveBeenCalled();
    busy = false;
    p.fire();
    await vi.advanceTimersByTimeAsync(2000);
    expect(await r).toBe('Done, all green.');
    expect(chat).toHaveBeenCalledWith('l1', { after: 5 });
  });

  it('keeps waiting when only the user message exists, then reads the reply from the next fetch', async () => {
    const p = port();
    const chat = vi.fn().mockResolvedValueOnce(page(6, [entry(6, 'user', 'go')])).mockResolvedValueOnce(page(7, [entry(7, 'assistant', 'ok')]));
    p.chat = chat;
    const r = awaitReply(p, { lineId: 'l1', cursor: 5 }, new AbortController().signal);
    await vi.advanceTimersByTimeAsync(2000);
    p.fire();
    await vi.advanceTimersByTimeAsync(2000);
    expect(await r).toBe('ok');
    expect(chat).toHaveBeenLastCalledWith('l1', { after: 6 });
  });

  it('ignores the previous answer while a queued message is not in the transcript yet', async () => {
    const p = port();
    const chat = vi
      .fn()
      .mockResolvedValueOnce(page(6, [entry(6, 'assistant', 'old answer')]))
      .mockResolvedValueOnce(page(8, [entry(7, 'user', 'next please'), entry(8, 'assistant', 'new answer')]));
    p.chat = chat;
    const r = awaitReply(p, { lineId: 'l1', cursor: 5, text: 'next please', queued: true }, new AbortController().signal);
    await vi.advanceTimersByTimeAsync(2000);
    p.fire();
    await vi.advanceTimersByTimeAsync(2000);
    expect(await r).toBe('new answer');
  });

  it('is not starved by a steady stream of activity', async () => {
    const p = port({ chat: vi.fn(async () => page(7, [entry(7, 'assistant', 'ok')])) });
    const r = awaitReply(p, { lineId: 'l1', cursor: 5 }, new AbortController().signal);
    for (let i = 0; i < 10; i++) {
      p.fire();
      await vi.advanceTimersByTimeAsync(400);
    }
    expect(await r).toBe('ok');
  });

  it('answers a session that needs input even though it is still marked busy', async () => {
    const p = port({ state: () => ({ busy: true, needsInput: true }), chat: vi.fn(async () => page(7, [entry(7, 'assistant', 'Which one?')])) });
    const r = awaitReply(p, { lineId: 'l1', cursor: 5 }, new AbortController().signal);
    await vi.advanceTimersByTimeAsync(2000);
    expect(await r).toBe('Which one?');
  });

  it('ends empty when aborted, already aborted, gone, or too slow, and stops listening', async () => {
    const off = vi.fn();
    const ctl = new AbortController();
    const p = port({ onActivity: () => off });
    const a = awaitReply(p, { lineId: 'l1', cursor: 0 }, ctl.signal);
    ctl.abort();
    expect(await a).toBe('');
    expect(off).toHaveBeenCalled();
    expect(await awaitReply(p, { lineId: 'l1', cursor: 0 }, ctl.signal)).toBe('');
    const gone = awaitReply(port({ state: () => null }), { lineId: 'l1', cursor: 0 }, new AbortController().signal);
    await vi.advanceTimersByTimeAsync(2000);
    expect(await gone).toBe('');
    const slow = awaitReply(port({ state: () => ({ busy: true, needsInput: false }) }), { lineId: 'l1', cursor: 0 }, new AbortController().signal, 1500, 5000);
    await vi.advanceTimersByTimeAsync(5001);
    expect(await slow).toBe('');
  });

  it('gives up quietly when the agent has no transcript to read a reply from', async () => {
    const p = port({ chat: vi.fn().mockRejectedValue(Object.assign(new Error('no transcript'), { status: 409 })) });
    const r = awaitReply(p, { lineId: 'l1', cursor: 0 }, new AbortController().signal);
    await vi.advanceTimersByTimeAsync(2000);
    expect(await r).toBe('');
  });

  it('survives a failed fetch and retries on the next activity', async () => {
    const p = port();
    const chat = vi.fn().mockRejectedValueOnce(new Error('offline')).mockResolvedValueOnce(page(7, [entry(7, 'assistant', 'back')]));
    p.chat = chat;
    const r = awaitReply(p, { lineId: 'l1', cursor: 5 }, new AbortController().signal);
    await vi.advanceTimersByTimeAsync(2000);
    p.fire();
    await vi.advanceTimersByTimeAsync(2000);
    expect(await r).toBe('back');
  });
});
