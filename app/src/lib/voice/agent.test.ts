import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { folded } from '../chat/mock';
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
    expect(await sendTo(p, ' fix it ', 'l1')).toEqual({ lineId: 'l1', cursor: 5, last: 0, text: 'fix it', queued: false });
    expect(p.sent[0]).toMatchObject({ text: 'fix it', lineIds: ['l1'], onlyIdle: true, queue: true });
  });

  it('queues the message behind a busy agent', async () => {
    const p = port({ state: () => ({ busy: true, needsInput: false }) });
    await sendTo(p, 'next', 'l1');
    expect(p.sent[0]).toMatchObject({ onlyIdle: true, queue: true });
  });

  it('sends even when the session has no transcript yet', async () => {
    const p = port({ chat: vi.fn().mockRejectedValue(Object.assign(new Error('no transcript'), { status: 409 })) });
    expect(await sendTo(p, 'hi', 'l1')).toEqual({ lineId: 'l1', cursor: 0, last: 0, text: 'hi', queued: false });
    expect(p.sent).toHaveLength(1);
  });

  it('sends to the session it is given, not to the one on screen', async () => {
    const p = port({ selectedLine: () => 'other' });
    await sendTo(p, 'x', 'l1');
    expect(p.sent[0].lineIds).toEqual(['l1']);
  });

  it('does not send any more once it was given up', async () => {
    const ctl = new AbortController();
    let answer!: (p: ChatPage) => void;
    const p = port({ chat: vi.fn(() => new Promise<ChatPage>((res) => (answer = res))) });
    const sent = sendTo(p, 'x', 'l1', ctl.signal);
    ctl.abort();
    answer(page(5));
    await expect(sent).rejects.toThrow();
    expect(p.sent).toHaveLength(0);
  });

  it('fails when the session is gone', async () => {
    await expect(sendTo(port({ state: () => null }), 'x', 'l1')).rejects.toBeInstanceOf(NoSession);
  });

  it('surfaces a refused or skipped send and an empty message', async () => {
    const skipped = port({ broadcast: vi.fn(async () => ({ id: 'b', results: [{ target: 'l1', result: 'skipped', reason: 'busy' }] }) as never) });
    await expect(sendTo(skipped, 'x', 'l1')).rejects.toThrow('busy');
    const refused = port({ broadcast: vi.fn(async () => ({ id: 'b', results: [{ target: 'l1', result: 'refused', reason: 'held' }] }) as never) });
    await expect(sendTo(refused, 'x', 'l1')).rejects.toThrow('held');
    await expect(sendTo(port(), '  ', 'l1')).rejects.toThrow('nothing to send');
    await expect(sendTo(port({ chat: vi.fn().mockRejectedValue(new Error('daemon down')) }), 'x', 'l1')).rejects.toThrow('daemon down');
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
    expect((await r)?.text).toBe('Done, all green.');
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
    expect((await r)?.text).toBe('ok');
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
    expect((await r)?.text).toBe('new answer');
  });

  it('follows a transcript that starts over, past older messages with the same words', async () => {
    const chat = vi
      .fn()
      .mockResolvedValueOnce(page(6, [entry(6, 'user', 'yes')]))
      .mockResolvedValue({ ...page(4, [entry(1, 'user', 'yes'), entry(2, 'assistant', 'old'), entry(3, 'user', 'yes'), entry(4, 'assistant', 'new')]), reset: true });
    const p = port({ chat });
    const r = awaitReply(p, { lineId: 'l1', cursor: 5, text: 'yes' }, new AbortController().signal);
    await vi.advanceTimersByTimeAsync(2000);
    p.fire();
    await vi.advanceTimersByTimeAsync(2000);
    expect((await r)?.text).toBe('new');
  });

  describe('when the transcript was reloaded meanwhile', () => {
    const at = (seq: number, kind: ChatEntry['kind'], text: string): ChatEntry => ({ ...entry(seq, kind, text), at: new Date(seq * 1000).toISOString() });
    const all = [at(1, 'user', 'continue'), at(2, 'assistant', 'old'), at(3, 'user', 'continue'), at(4, 'assistant', 'step'), ...Array.from({ length: 6 }, (_, i) => at(5 + i, 'tool', '')), at(11, 'assistant', 'done')];
    const served = (list: ChatEntry[]) =>
      vi.fn(async (_id: string, q: { before?: number }) => {
        const upTo = q.before === undefined ? list : list.filter((e) => e.seq < q.before!);
        return { ...page(11, upTo.slice(-3)), reset: q.before === undefined, more: upTo.length > 3 };
      });
    const wait = async (list: ChatEntry[], t: object) => {
      const chat = served(list);
      const ctl = new AbortController();
      const r = awaitReply(port({ chat }), { lineId: 'l1', cursor: 5, ...t }, ctl.signal);
      await vi.advanceTimersByTimeAsync(3000);
      ctl.abort();
      return { reply: (await r)?.text, calls: chat.mock.calls.length };
    };

    it('goes back page by page to the message and reads its reply', async () => {
      expect(await wait(all, { text: 'continue', last: 2000, queued: true })).toEqual({ reply: 'done', calls: 4 });
      expect(await wait(all, { text: 'continue' })).toMatchObject({ reply: 'done' });
    });

    it('knows a message whose text the chat folds as a paste', async () => {
      const text = Array.from({ length: 40 }, (_, i) => `row ${i}`).join('\n');
      const long = all.map((e) => (e.kind === 'user' ? { ...e, ...folded(text) } : e));
      expect(await wait(long, { text, last: 2000, queued: true })).toMatchObject({ reply: 'done' });
      expect(await wait(long, { text })).toEqual({ reply: 'done', calls: 3 });
    });

    it('goes on paging after a page that failed', async () => {
      const chat = served(all);
      const serve = chat.getMockImplementation()!;
      let failed = false;
      chat.mockImplementation(async (id, q: { before?: number; after?: number }) => {
        if (q.before !== undefined && !failed) {
          failed = true;
          throw new Error('restarting');
        }
        return q.after === 11 ? { ...page(11), reset: false } : serve(id, q);
      });
      const r = awaitReply(port({ chat }), { lineId: 'l1', cursor: 5, text: 'continue', last: 2000, queued: true }, new AbortController().signal);
      await vi.advanceTimersByTimeAsync(10_000);
      expect((await r)?.text).toBe('done');
    });

    it('tries less and less often, then waits, when only the older pages fail', async () => {
      const serve = served(all).getMockImplementation()!;
      const chat = vi.fn(async (id: string, q: { before?: number }) => (q.before === undefined ? serve(id, q) : Promise.reject(new Error('down'))));
      const ctl = new AbortController();
      const r = awaitReply(port({ chat }), { lineId: 'l1', cursor: 5, text: 'continue', last: 2000, queued: true }, ctl.signal);
      await vi.advanceTimersByTimeAsync(60 * 60_000);
      expect(chat.mock.calls.length).toBeLessThan(20);
      ctl.abort();
      expect(await r).toBeNull();
    });

    it('does not take the very last entry before the message for it', async () => {
      const list = [at(1, 'assistant', 'hi'), at(2, 'user', 'continue')];
      expect((await wait([...list, at(3, 'assistant', 'old')], { text: 'continue', last: 2000, lastId: 'e2', queued: true })).reply).toBeUndefined();
    });

    it('finds a message dated the same second as the entry before it, and prefers a later one', async () => {
      expect((await wait(all, { text: 'continue', last: 3000, queued: true })).reply).toBe('done');
      const same = [at(1, 'user', 'go'), at(2, 'assistant', 'old'), at(3, 'user', 'go'), at(4, 'assistant', 'new')];
      same[0].at = same[1].at;
      expect((await wait(same, { text: 'go', last: 2000, queued: true })).reply).toBe('new');
    });

    it('reads the last reply when the message is no longer found', async () => {
      expect((await wait(all.filter((e) => e.kind !== 'user'), { text: 'continue' })).reply).toBe('done');
    });

    it('does not take an older message with the same words for the one still in the queue', async () => {
      expect((await wait(all.slice(0, 2), { text: 'continue', last: 2000, queued: true })).reply).toBeUndefined();
    });
  });

  it('does not take a longer message typed by hand for a short one in the queue', async () => {
    const all = [entry(6, 'user', 'do you know why?'), entry(7, 'assistant', 'hand')];
    const p = port({ chat: vi.fn(async () => page(all.length + 5, all)) });
    const r = awaitReply(p, { lineId: 'l1', cursor: 5, text: 'no', queued: true }, new AbortController().signal);
    await vi.advanceTimersByTimeAsync(2000);
    all.push(entry(8, 'user', 'no'), entry(9, 'assistant', 'mine'));
    p.fire();
    await vi.advanceTimersByTimeAsync(2000);
    expect((await r)?.text).toBe('mine');
  });

  it('is not starved by a steady stream of activity', async () => {
    const p = port({ chat: vi.fn(async () => page(7, [entry(7, 'assistant', 'ok')])) });
    const r = awaitReply(p, { lineId: 'l1', cursor: 5 }, new AbortController().signal);
    for (let i = 0; i < 10; i++) {
      p.fire();
      await vi.advanceTimersByTimeAsync(400);
    }
    expect((await r)?.text).toBe('ok');
  });

  it('reads what the agent asks once and still returns the reply that follows the answer', async () => {
    const p = port();
    let st = { busy: true, needsInput: true };
    p.state = () => st;
    const said = [entry(7, 'assistant', 'Which one?')];
    p.chat = vi.fn(async () => page(said.length + 6, said));
    const interim = vi.fn();
    const r = awaitReply(p, { lineId: 'l1', cursor: 5 }, new AbortController().signal, interim);
    for (let i = 0; i < 3; i++) {
      p.fire();
      await vi.advanceTimersByTimeAsync(2000);
    }
    expect(interim).toHaveBeenCalledTimes(1);
    expect(interim).toHaveBeenCalledWith({ id: 'e7', text: 'Which one?' });
    st = { busy: true, needsInput: false };
    p.fire();
    await vi.advanceTimersByTimeAsync(2000);
    said.push(entry(8, 'assistant', 'Done with the second one.'));
    st = { busy: false, needsInput: false };
    p.fire();
    await vi.advanceTimersByTimeAsync(2000);
    expect(await r).toEqual({ id: 'e8', text: 'Done with the second one.' });
  });

  it('waits through an approval that has no text and lasts for minutes', async () => {
    const p = port();
    let st = { busy: true, needsInput: true };
    p.state = () => st;
    let said: ChatEntry[] = [entry(6, 'user', 'go')];
    p.chat = vi.fn(async () => page(6, said));
    const r = awaitReply(p, { lineId: 'l1', cursor: 5, text: 'go' }, new AbortController().signal);
    await vi.advanceTimersByTimeAsync(20 * 60_000);
    said = [...said, entry(7, 'assistant', 'Approved and done.')];
    st = { busy: false, needsInput: false };
    p.fire();
    await vi.advanceTimersByTimeAsync(2000);
    expect((await r)?.text).toBe('Approved and done.');
  });

  it('returns its own reply when another message was sent right after it', async () => {
    const all = [entry(6, 'user', 'first'), entry(7, 'assistant', 'one'), entry(8, 'user', 'second'), entry(9, 'assistant', 'two')];
    const p = port({ chat: vi.fn(async () => page(9, all)) });
    const signal = new AbortController().signal;
    const one = awaitReply(p, { lineId: 'l1', cursor: 5, text: 'first' }, signal);
    const two = awaitReply(p, { lineId: 'l1', cursor: 5, text: 'second', queued: true }, signal);
    await vi.advanceTimersByTimeAsync(2000);
    expect((await one)?.text).toBe('one');
    expect((await two)?.text).toBe('two');
  });

  it.each([
    ['run the tests in the login module', 'run the tests'],
    ['run the tests', 'run the tests'],
  ])('tells %j and %j apart, each with its own reply', async (first, second) => {
    const all = [entry(6, 'user', first), entry(7, 'assistant', 'one'), entry(8, 'user', second), entry(9, 'assistant', 'two')];
    const p = port({ chat: vi.fn(async () => page(9, all)) });
    const signal = new AbortController().signal;
    const waits = [first, second].map((text) => awaitReply(p, { lineId: 'l1', cursor: 5, text, queued: true }, signal));
    await vi.advanceTimersByTimeAsync(2000);
    expect((await Promise.all(waits)).map((r) => r?.text)).toEqual(['one', 'two']);
  });

  it('ends empty when aborted, already aborted, gone, or too slow, and stops listening', async () => {
    const off = vi.fn();
    const ctl = new AbortController();
    const p = port({ onActivity: () => off });
    const a = awaitReply(p, { lineId: 'l1', cursor: 0 }, ctl.signal);
    ctl.abort();
    expect(await a).toBeNull();
    expect(off).toHaveBeenCalled();
    expect(await awaitReply(p, { lineId: 'l1', cursor: 0 }, ctl.signal)).toBeNull();
    const gone = awaitReply(port({ state: () => null }), { lineId: 'l1', cursor: 0 }, new AbortController().signal);
    await vi.advanceTimersByTimeAsync(2000);
    expect(await gone).toBeNull();
    const slow = awaitReply(port({ state: () => ({ busy: true, needsInput: false }) }), { lineId: 'l1', cursor: 0 }, new AbortController().signal, undefined, 1500, 5000);
    await vi.advanceTimersByTimeAsync(5001);
    expect(await slow).toBeNull();
  });

  it('gives up quietly when the agent has no transcript to read a reply from', async () => {
    const p = port({ chat: vi.fn().mockRejectedValue(Object.assign(new Error('no transcript'), { status: 409 })) });
    const r = awaitReply(p, { lineId: 'l1', cursor: 0 }, new AbortController().signal);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(await r).toBeNull();
  });

  it('reads the first reply of a session whose transcript is only created by that message', async () => {
    const p = port();
    let busy = true;
    p.state = () => ({ busy, needsInput: false });
    p.chat = vi.fn(async () => page(2, [entry(1, 'user', 'go'), entry(2, 'assistant', 'hello')]));
    const r = awaitReply(p, { lineId: 'l1', cursor: 0, text: 'go' }, new AbortController().signal);
    await vi.advanceTimersByTimeAsync(40_000);
    busy = false;
    p.fire();
    await vi.advanceTimersByTimeAsync(2000);
    expect((await r)?.text).toBe('hello');
  });

  it('tries a failed fetch again by itself, less and less often, then waits for the session to move', async () => {
    const chat = vi.fn().mockRejectedValue(new Error('offline'));
    const p = port({ chat });
    const ctl = new AbortController();
    const r = awaitReply(p, { lineId: 'l1', cursor: 5 }, ctl.signal);
    await vi.advanceTimersByTimeAsync(10 * 60_000);
    expect(chat.mock.calls.length).toBeGreaterThan(3);
    expect(chat.mock.calls.length).toBeLessThan(16);
    const calls = chat.mock.calls.length;
    await vi.advanceTimersByTimeAsync(60 * 60_000);
    expect(chat).toHaveBeenCalledTimes(calls);
    chat.mockResolvedValue(page(7, [entry(7, 'assistant', 'back')]));
    p.fire();
    await vi.advanceTimersByTimeAsync(2000);
    expect((await r)?.text).toBe('back');
    ctl.abort();
  });

  it('survives a failed fetch and retries on the next activity', async () => {
    const p = port();
    const chat = vi.fn().mockRejectedValueOnce(new Error('offline')).mockResolvedValueOnce(page(7, [entry(7, 'assistant', 'back')]));
    p.chat = chat;
    const r = awaitReply(p, { lineId: 'l1', cursor: 5 }, new AbortController().signal);
    await vi.advanceTimersByTimeAsync(2000);
    p.fire();
    await vi.advanceTimersByTimeAsync(2000);
    expect((await r)?.text).toBe('back');
  });
});
