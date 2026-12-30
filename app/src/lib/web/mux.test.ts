import { afterEach, describe, expect, it, vi } from 'vitest';
import { utf8 } from './bytes';
import { CLOSE, DATA, EOF, INITIAL_WINDOW, MAX_DATA, MAX_PAYLOAD, Mux, OPEN, OPEN_ERR, OPEN_OK, PING, PING_MS, PONG, WINDOW, encode, type ByteChannel } from './mux';

function channel() {
  const sent: { kind: number; id: number; payload: Uint8Array }[] = [];
  const ch: ByteChannel = {
    onData: null,
    onClose: null,
    write: async (d) => {
      const v = new DataView(d.buffer, d.byteOffset);
      sent.push({ kind: d[0], id: v.getUint32(1), payload: d.slice(9) });
    },
    close: () => {},
  };
  return { ch, sent, push: (kind: number, id: number, payload?: Uint8Array) => ch.onData!(encode(kind, id, payload)) };
}

const flush = () => new Promise((r) => setTimeout(r, 0));

afterEach(() => vi.useRealTimers());

describe('Mux', () => {
  it('opens a stream and resolves on OPEN_OK', async () => {
    const { ch, sent, push } = channel();
    const mux = new Mux(ch);
    const p = mux.open('daemon');
    await flush();
    expect(sent[0].kind).toBe(OPEN);
    expect(new TextDecoder().decode(sent[0].payload)).toBe('daemon');
    push(OPEN_OK, sent[0].id);
    const s = await p;
    expect(s.id).toBe(sent[0].id);
    mux.close();
  });

  it('keeps waiting when a stray frame arrives for a stream that is still opening', async () => {
    const { ch, sent, push } = channel();
    const mux = new Mux(ch);
    const p = mux.open('daemon');
    await flush();
    push(DATA, sent[0].id, Uint8Array.of(1));
    push(OPEN_OK, sent[0].id);
    await expect(p).resolves.toMatchObject({ id: sent[0].id });
    mux.close();
  });

  it('rejects an open the proxy refuses', async () => {
    const { ch, sent, push } = channel();
    const mux = new Mux(ch);
    const p = mux.open('tcp:1');
    await flush();
    push(OPEN_ERR, sent[0].id, utf8('refused'));
    await expect(p).rejects.toThrow('refused');
    mux.close();
  });

  it('delivers data across frames split anywhere, and returns credit in steps', async () => {
    const { ch, sent, push } = channel();
    const mux = new Mux(ch);
    const p = mux.open('daemon');
    await flush();
    push(OPEN_OK, 1);
    const s = await p;
    const got: number[] = [];
    s.onData = (d) => got.push(d.length);
    const frame = encode(DATA, 1, new Uint8Array(MAX_DATA));
    ch.onData!(frame.subarray(0, 4));
    ch.onData!(frame.subarray(4, 20));
    ch.onData!(frame.subarray(20));
    expect(got).toEqual([MAX_DATA]);
    await flush();
    const win = sent.find((f) => f.kind === WINDOW)!;
    expect(new DataView(win.payload.buffer, win.payload.byteOffset).getUint32(0)).toBe(MAX_DATA);
    mux.close();
  });

  it('chunks writes to 32 KiB and waits for credit when the window is spent', async () => {
    const { ch, sent, push } = channel();
    const mux = new Mux(ch);
    const p = mux.open('daemon');
    await flush();
    push(OPEN_OK, 1);
    const s = await p;
    let done = false;
    const w = s.write(new Uint8Array(INITIAL_WINDOW + 10)).then(() => (done = true));
    await flush();
    const data = sent.filter((f) => f.kind === DATA);
    expect(data.every((f) => f.payload.length <= MAX_DATA)).toBe(true);
    expect(data.reduce((n, f) => n + f.payload.length, 0)).toBe(INITIAL_WINDOW);
    expect(done).toBe(false);
    push(WINDOW, 1, Uint8Array.of(0, 0, 0, 100));
    await w;
    expect(sent.filter((f) => f.kind === DATA).reduce((n, f) => n + f.payload.length, 0)).toBe(INITIAL_WINDOW + 10);
    mux.close();
  });

  it('half-closes, closes and reports the peer closing', async () => {
    const { ch, sent, push } = channel();
    const mux = new Mux(ch);
    const p = mux.open('daemon');
    await flush();
    push(OPEN_OK, 1);
    const s = await p;
    const events: string[] = [];
    s.onEof = () => events.push('eof');
    s.onClose = () => events.push('close');
    push(EOF, 1);
    s.sendEof();
    await flush();
    expect(sent.some((f) => f.kind === EOF)).toBe(true);
    push(CLOSE, 1);
    expect(events).toEqual(['eof', 'close']);
    await expect(s.write(Uint8Array.of(1))).rejects.toThrow('stream closed');
    mux.close();
  });

  it('sends CLOSE when the app closes a stream, once', async () => {
    const { ch, sent, push } = channel();
    const mux = new Mux(ch);
    const p = mux.open('daemon');
    await flush();
    push(OPEN_OK, 1);
    const s = await p;
    s.close();
    s.close();
    await flush();
    expect(sent.filter((f) => f.kind === CLOSE)).toHaveLength(1);
    mux.close();
  });

  it('answers PING with the same payload and ignores unknown frames and streams', async () => {
    const { ch, sent, push } = channel();
    const mux = new Mux(ch);
    push(PING, 0, Uint8Array.of(7, 7));
    push(99, 5);
    push(DATA, 42, Uint8Array.of(1));
    await flush();
    expect(sent.at(-1)).toMatchObject({ kind: PONG, id: 0 });
    expect([...sent.at(-1)!.payload]).toEqual([7, 7]);
    mux.close();
  });

  it('reads frames handed over as leftover from the bootstrap', async () => {
    const { ch, sent } = channel();
    const mux = new Mux(ch, encode(PING, 0, Uint8Array.of(1)));
    await flush();
    expect(sent[0].kind).toBe(PONG);
    mux.close();
  });

  it('dies on an oversized frame and fails pending opens and open streams', async () => {
    const { ch, push } = channel();
    const mux = new Mux(ch);
    const dead = vi.fn();
    mux.onDead = dead;
    const opened = mux.open('daemon');
    await flush();
    push(OPEN_OK, 1);
    const s = await opened;
    const closed = vi.fn();
    s.onClose = closed;
    const pending = mux.open('daemon');
    await flush();
    const bad = new Uint8Array(9);
    new DataView(bad.buffer).setUint32(5, MAX_PAYLOAD + 1);
    ch.onData!(bad);
    await expect(pending).rejects.toThrow('mux frame');
    expect(closed).toHaveBeenCalled();
    expect(dead).toHaveBeenCalledWith(expect.stringContaining('mux frame'));
    await expect(mux.open('daemon')).rejects.toThrow();
    await expect(mux.send(new Uint8Array(1))).rejects.toThrow();
  });

  it('dies when the channel closes', () => {
    const { ch } = channel();
    const mux = new Mux(ch);
    const dead = vi.fn();
    mux.onDead = dead;
    ch.onClose!();
    expect(dead).toHaveBeenCalledWith('the connection closed');
  });

  it('pings every 15 s while visible and treats two missed pongs as a dead link', async () => {
    vi.useFakeTimers();
    const { ch, sent } = channel();
    let visible = true;
    const mux = new Mux(ch, undefined, () => visible);
    const dead = vi.fn();
    mux.onDead = dead;
    await vi.advanceTimersByTimeAsync(PING_MS);
    expect(sent.filter((f) => f.kind === PING)).toHaveLength(1);
    visible = false;
    await vi.advanceTimersByTimeAsync(PING_MS * 5);
    expect(sent.filter((f) => f.kind === PING)).toHaveLength(1);
    expect(dead).not.toHaveBeenCalled();
    visible = true;
    await vi.advanceTimersByTimeAsync(PING_MS);
    expect(dead).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(PING_MS);
    expect(dead).toHaveBeenCalledWith('the server stopped answering');
  });

  it('keeps the link alive while pongs arrive', async () => {
    vi.useFakeTimers();
    const { ch, push } = channel();
    const mux = new Mux(ch);
    const dead = vi.fn();
    mux.onDead = dead;
    const pong = vi.fn();
    mux.onPong = pong;
    for (let i = 0; i < 6; i++) {
      await vi.advanceTimersByTimeAsync(PING_MS);
      push(PONG, 0);
    }
    expect(dead).not.toHaveBeenCalled();
    expect(pong).toHaveBeenCalledTimes(6);
    mux.close();
  });
});
