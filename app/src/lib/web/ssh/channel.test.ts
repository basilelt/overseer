import { describe, expect, it, vi } from 'vitest';
import { Channel, INITIAL_WINDOW, MAX_PACKET } from './channel';
import { MSG } from './kex';

function make() {
  const sent: Uint8Array[] = [];
  const host = {
    send: vi.fn(async (p: Uint8Array) => void sent.push(p)),
    release: vi.fn(),
  };
  const ch = new Channel(4, host);
  ch.open(9, 1000, 500);
  return { ch, host, sent };
}

describe('Channel', () => {
  it('rejects data beyond the receive window as a protocol violation', () => {
    const { ch } = make();
    expect(() => ch.receive(new Uint8Array(INITIAL_WINDOW + 1), false)).toThrow('exceeds the window');
  });

  it('grants the window back once half of it was consumed', () => {
    const { ch, sent } = make();
    ch.onData = () => {};
    ch.receive(new Uint8Array(INITIAL_WINDOW / 2 - 1), false);
    expect(sent).toHaveLength(0);
    ch.receive(new Uint8Array(1), false);
    expect(sent).toHaveLength(1);
    expect(sent[0][0]).toBe(MSG.CHANNEL_WINDOW_ADJUST);
    expect(new DataView(sent[0].buffer, sent[0].byteOffset).getUint32(5)).toBe(INITIAL_WINDOW / 2);
    expect(ch.recvWindow).toBe(INITIAL_WINDOW);
  });

  it('caps the peer window at 2^32-1 and never sends more than the packet limit', async () => {
    const { ch, sent } = make();
    ch.adjust(0xffffffff);
    expect(ch.sendWindow).toBe(0xffffffff);
    ch.open(9, 0xffffffff, 100000);
    await ch.write(new Uint8Array(MAX_PACKET + 1));
    expect(sent).toHaveLength(2);
    expect(sent[0].length).toBeLessThanOrEqual(MAX_PACKET + 9);
  });

  it('closes once when the peer closes and replies with its own close', () => {
    const { ch, host, sent } = make();
    const closed = vi.fn();
    ch.onClose = closed;
    ch.exitStatus = 5;
    ch.remoteClosed();
    ch.remoteClosed();
    expect(closed).toHaveBeenCalledOnce();
    expect(closed).toHaveBeenCalledWith(5);
    expect(sent.filter((p) => p[0] === MSG.CHANNEL_CLOSE)).toHaveLength(1);
    expect(host.release).toHaveBeenCalledWith(4);
  });

  it('ignores data after the local side closed', () => {
    const { ch } = make();
    const got = vi.fn();
    ch.onData = got;
    ch.close();
    ch.receive(Uint8Array.of(1), false);
    expect(got).not.toHaveBeenCalled();
  });

  it('fires a late eof handler once the buffered data was read', () => {
    const { ch } = make();
    ch.receive(Uint8Array.of(1), false);
    ch.receiveEof();
    const eof = vi.fn();
    ch.onEof = eof;
    expect(eof).not.toHaveBeenCalled();
    const data = vi.fn();
    ch.onData = data;
    expect(data).toHaveBeenCalledWith(Uint8Array.of(1));
    ch.onEof = eof;
    expect(eof).toHaveBeenCalledOnce();
  });
});
