import { afterEach, describe, expect, it, vi } from 'vitest';

const invoke = vi.hoisted(() => vi.fn());
vi.mock('@tauri-apps/api/core', () => ({
  invoke,
  Channel: class {
    onmessage: ((m: unknown) => void) | null = null;
  },
}));

import { EVENT_BATCH_MS } from './event-batch';
import { fromBase64, joinPieces, TauriDaemon, WRITE_WAIT_MS } from './tauri-client';

afterEach(() => invoke.mockReset());

describe('TauriDaemon device key', () => {
  it('reads, rotates, sends, removes the old and forgets the previous device key through the native commands', async () => {
    invoke.mockResolvedValue({ kind: 'rsa-3072' });
    const d = new TauriDaemon();
    await d.keystoreState();
    await d.deviceKey();
    await d.newDeviceKey('ecdsa-p384');
    await d.forgetPreviousDeviceKey();
    await d.sendDeviceKey('h1');
    await d.removeOldDeviceKey('h1');
    expect(invoke.mock.calls).toEqual([
      ['direct_keystore_state'],
      ['direct_device_key'],
      ['direct_device_key_new', { kind: 'ecdsa-p384', replace: false }],
      ['direct_device_key_forget_previous'],
      ['direct_device_key_send', { id: 'h1' }],
      ['direct_device_key_remove_old', { id: 'h1' }],
    ]);
  });
});

describe('TauriDaemon connection', () => {
  it('asks for agent forwarding only when told to', async () => {
    invoke.mockResolvedValue(undefined);
    const d = new TauriDaemon();
    const target = { kind: 'ssh' as const, host: 'prod', label: 'prod' };
    await d.connect(target, () => {});
    expect(invoke).toHaveBeenLastCalledWith('conn_connect', expect.objectContaining({ target, forwardAgent: false }));
    await d.connect(target, () => {}, { forwardAgent: true });
    expect(invoke).toHaveBeenLastCalledWith('conn_connect', expect.objectContaining({ forwardAgent: true }));
  });
});

describe('TauriDaemon slots', () => {
  it('sends no slot for the window connection, as before', async () => {
    invoke.mockResolvedValue({ status: 200, body: [] });
    const d = new TauriDaemon();
    await d.request('GET', '/v1/lines');
    await d.disconnect();
    await d.wake();
    expect(invoke).toHaveBeenCalledWith('daemon_request', { method: 'GET', path: '/v1/lines', body: null });
    expect(invoke).toHaveBeenCalledWith('conn_disconnect', undefined);
    expect(invoke).toHaveBeenCalledWith('conn_wake', undefined);
  });

  it('routes every connection call of an extra host through its slot', async () => {
    invoke.mockImplementation(async (cmd: string) => (cmd === 'daemon_request' ? { status: 200, body: [] } : cmd === 'term_attach' || cmd === 'daemon_events' || cmd === 'ports_watch' ? 7 : undefined));
    const d = new TauriDaemon('h2');
    await d.request('GET', '/v1/lines');
    await d.connect({ kind: 'ssh', host: 'prod', label: 'prod' }, () => {});
    const io = await d.attachTerm('t1', () => {});
    io.write('x');
    io.resize(80, 24);
    io.resize(80, 24, { width: 9, height: 18 });
    io.close();
    const off = d.subscribe(() => {});
    off();
    const unwatch = d.watchPorts(() => {});
    unwatch();
    await d.forwardPort(3000);
    await d.unforwardPort(3000);
    await d.configurePorts({ autoForward: true, ignore: '', localhostOnly: true } as never);
    await d.answerPrompt(1, 'yes');
    await d.disconnect();
    await d.wake();
    await d.restartServer();
    await d.sshHosts();
    await d.dropSlots();
    await Promise.resolve();
    expect(invoke).toHaveBeenCalledWith('conn_drop_slots');
    expect(invoke).toHaveBeenCalledWith('term_resize', { slot: 'h2', attach: 7, cols: 80, rows: 24, cellWidth: 9, cellHeight: 18 });
    const scoped = invoke.mock.calls.filter(([cmd]) => cmd !== 'ssh_hosts' && cmd !== 'conn_drop_slots');
    expect(scoped.length).toBeGreaterThan(10);
    for (const [cmd, args] of scoped) expect([cmd, (args as { slot?: string })?.slot]).toEqual([cmd, 'h2']);
    expect(invoke.mock.calls.find(([cmd]) => cmd === 'ssh_hosts')).toEqual(['ssh_hosts']);
  });

  it('hands the events of a burst over together and a lone event at once', async () => {
    vi.useFakeTimers();
    try {
      invoke.mockResolvedValue(7);
      const d = new TauriDaemon();
      const batches: string[][] = [];
      const single: string[] = [];
      const off = d.subscribe(
        (e) => single.push(e.id),
        (events) => batches.push(events.map((e) => e.id)),
      );
      const channel = invoke.mock.calls.find((c) => c[0] === 'daemon_events')![1].onEvent as { onmessage: (m: unknown) => void };
      const ev = (id: string) => ({ id, type: 'line.updated', at: '', data: {} });
      channel.onmessage(ev('1'));
      for (const id of ['2', '3', '4']) channel.onmessage(ev(id));
      expect(batches).toEqual([['1']]);
      await vi.advanceTimersByTimeAsync(EVENT_BATCH_MS);
      expect(batches).toEqual([['1'], ['2', '3', '4']]);
      channel.onmessage(ev('5'));
      off();
      await vi.advanceTimersByTimeAsync(EVENT_BATCH_MS);
      channel.onmessage(ev('6'));
      expect(batches).toHaveLength(2);
      expect(single).toEqual([]);
      await vi.waitFor(() => expect(invoke).toHaveBeenCalledWith('daemon_events_stop', { sub: 7 }));
    } finally {
      vi.useRealTimers();
    }
  });

  it('calls a subscriber without a batch handler once per event, in order', async () => {
    vi.useFakeTimers();
    try {
      invoke.mockResolvedValue(7);
      const seen: string[] = [];
      new TauriDaemon().subscribe((e) => seen.push(e.id));
      const channel = invoke.mock.calls.find((c) => c[0] === 'daemon_events')![1].onEvent as { onmessage: (m: unknown) => void };
      for (const id of ['a', 'b', 'c']) channel.onmessage({ id, type: 'line.updated', at: '', data: {} });
      expect(seen).toEqual(['a']);
      await vi.advanceTimersByTimeAsync(EVENT_BATCH_MS);
      expect(seen).toEqual(['a', 'b', 'c']);
    } finally {
      vi.useRealTimers();
    }
  });

  it('turns an error status into a DaemonError', async () => {
    invoke.mockResolvedValue({ status: 404, body: { error: 'gone' } });
    await expect(new TauriDaemon('h2').request('GET', '/v1/x')).rejects.toMatchObject({ status: 404, message: 'gone' });
  });
});

describe('TauriDaemon terminal output', () => {
  type Ch = { onmessage: (m: unknown) => void };
  const attached = async () => {
    invoke.mockResolvedValue(3);
    const got: number[][] = [];
    const closed = vi.fn();
    await new TauriDaemon().attachTerm('t1', (b) => got.push([...b]), closed);
    const ch = (invoke.mock.calls[0][1] as { onData: Ch }).onData;
    return { ch, got, closed };
  };

  it('decodes the base64 frames the native side sends, in order', async () => {
    const { ch, got, closed } = await attached();
    ch.onmessage('G1sxbWhp');
    ch.onmessage('');
    ch.onmessage('/wAK');
    expect(got).toEqual([[27, 91, 49, 109, 104, 105], [], [255, 0, 10]]);
    expect(closed).not.toHaveBeenCalled();
  });

  it('says how much history comes first', async () => {
    invoke.mockResolvedValue(3);
    const replay = vi.fn();
    const data = vi.fn();
    await new TauriDaemon().attachTerm('t1', data, undefined, replay);
    (invoke.mock.calls[0][1] as { onData: Ch }).onData.onmessage(12000);
    expect(replay).toHaveBeenCalledWith(12000);
    expect(data).not.toHaveBeenCalled();
  });

  it('reports the end of the stream on an empty array', async () => {
    const { ch, got, closed } = await attached();
    ch.onmessage([]);
    expect(closed).toHaveBeenCalledOnce();
    expect(got).toEqual([]);
  });

  it('decodes base64 without the native decoder', () => {
    const native = (Uint8Array as unknown as { fromBase64?: unknown }).fromBase64;
    Object.defineProperty(Uint8Array, 'fromBase64', { value: undefined, configurable: true, writable: true });
    try {
      expect([...fromBase64('AAH/gA==')]).toEqual([0, 1, 255, 128]);
      expect(fromBase64('')).toHaveLength(0);
    } finally {
      Object.defineProperty(Uint8Array, 'fromBase64', { value: native, configurable: true, writable: true });
    }
  });
});

describe('TauriDaemon event pieces', () => {
  it('passes a whole event through as it is', () => {
    const got: unknown[] = [];
    joinPieces((e) => got.push(e))({ type: 'line.updated', id: '1' });
    expect(got).toEqual([{ type: 'line.updated', id: '1' }]);
  });

  it('joins the pieces of a big event and parses it once the last one arrives', () => {
    const got: unknown[] = [];
    const on = joinPieces((e) => got.push(e));
    const text = JSON.stringify({ type: 'lines', body: 'é"\\'.repeat(5) });
    on([text.slice(0, 7), false]);
    on([text.slice(7, 20), false]);
    expect(got).toEqual([]);
    on([text.slice(20), true]);
    on({ type: 'next' } as never);
    expect(got).toEqual([JSON.parse(text), { type: 'next' }]);
  });

  it('drops a malformed event and keeps the stream going', () => {
    const err = vi.spyOn(console, 'error').mockImplementation(() => {});
    try {
      const got: unknown[] = [];
      const on = joinPieces((e) => got.push(e));
      on(['{"type":', true]);
      on(['{"type":"ok"}', true]);
      expect(got).toEqual([{ type: 'ok' }]);
      expect(err).toHaveBeenCalledOnce();
    } finally {
      err.mockRestore();
    }
  });

  it('subscribe hands joined events to the subscriber', async () => {
    vi.useFakeTimers();
    try {
      invoke.mockResolvedValue(5);
      const seen: unknown[] = [];
      const off = new TauriDaemon().subscribe((e) => seen.push(e));
      const ch = (invoke.mock.calls[0][1] as { onEvent: { onmessage: (m: unknown) => void } }).onEvent;
      ch.onmessage(['{"type":"a",', false]);
      ch.onmessage(['"n":1}', true]);
      await vi.runAllTimersAsync();
      expect(seen).toEqual([{ type: 'a', n: 1 }]);
      off();
    } finally {
      vi.useRealTimers();
    }
  });
});

describe('TauriDaemon terminal input', () => {
  const writes = () => invoke.mock.calls.filter(([c]) => c === 'term_write').map(([, a]) => (a as { data: string }).data);

  it('sends typed text in order, one command at a time', async () => {
    const answers: ((ok: boolean) => void)[] = [];
    invoke.mockImplementation((cmd: string) => (cmd === 'term_write' ? new Promise<void>((ok, no) => answers.push((v) => (v ? ok() : no(new Error('closed'))))) : Promise.resolve(3)));
    const io = await new TauriDaemon().attachTerm('t1', () => {});
    for (const c of 'abc') io.write(c);
    expect(writes()).toEqual(['a']);
    answers[0](true);
    await vi.waitFor(() => expect(writes()).toEqual(['a', 'bc']));
    io.write('d');
    answers[1](false);
    await vi.waitFor(() => expect(writes()).toEqual(['a', 'bc', 'd']));
    io.write('e');
    io.close();
    expect(invoke.mock.lastCall?.[0]).toBe('term_write');
    answers[2](true);
    await vi.waitFor(() => expect(writes()).toEqual(['a', 'bc', 'd', 'e']));
    answers[3](true);
    await vi.waitFor(() => expect(invoke.mock.lastCall?.[0]).toBe('term_detach'));
  });

  it('goes on after a while when a command never answers, and still closes', async () => {
    vi.useFakeTimers();
    try {
      invoke.mockImplementation((cmd: string) => (cmd === 'term_write' ? new Promise(() => {}) : Promise.resolve(3)));
      const io = await new TauriDaemon().attachTerm('t1', () => {});
      for (const c of 'abc') io.write(c);
      vi.advanceTimersByTime(WRITE_WAIT_MS);
      expect(writes()).toEqual(['a', 'bc']);
      io.close();
      vi.advanceTimersByTime(WRITE_WAIT_MS);
      expect(invoke.mock.lastCall?.[0]).toBe('term_detach');
      expect(vi.getTimerCount()).toBe(0);
    } finally {
      vi.useRealTimers();
    }
  });
});
