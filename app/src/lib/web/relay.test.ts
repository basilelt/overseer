import { describe, expect, it, vi } from 'vitest';
import { connectRelay, relayError, relayUrl } from './relay';

class FakeWs {
  static last: FakeWs;
  static OPEN = 1;
  readyState = 1;
  binaryType = '';
  sent: unknown[] = [];
  closed = false;
  onopen: (() => void) | null = null;
  onmessage: ((e: { data: unknown }) => void) | null = null;
  onerror: (() => void) | null = null;
  onclose: ((e: { reason: string }) => void) | null = null;
  constructor(readonly url: string) {
    if (url.includes('throws')) throw new Error('bad url');
    FakeWs.last = this;
  }
  send(d: unknown) {
    this.sent.push(d);
  }
  close() {
    this.closed = true;
  }
}
const WS = FakeWs as unknown as typeof WebSocket;

describe('relayUrl', () => {
  it('adds the target as the to parameter and keeps the rest of the address', () => {
    expect(relayUrl('wss://relay.example.com/ssh', 'srv.lan', 22)).toBe('wss://relay.example.com/ssh?to=srv.lan%3A22');
    expect(relayUrl('ws://127.0.0.1:8022/ssh?k=1', 'a', 2222)).toBe('ws://127.0.0.1:8022/ssh?k=1&to=a%3A2222');
  });

  it('brackets an IPv6 address', () => {
    expect(decodeURIComponent(relayUrl('wss://r/ssh', '::1', 22))).toContain('to=[::1]:22');
  });

  it('refuses anything but ws and wss', () => {
    expect(() => relayUrl('https://r/ssh', 'a', 1)).toThrow('wss://');
    expect(() => relayUrl('nope', 'a', 1)).toThrow();
  });
});

describe('connectRelay', () => {
  it('resolves on open and passes bytes both ways', async () => {
    const p = connectRelay('wss://r/ssh?to=a%3A22', undefined, WS);
    const ws = FakeWs.last;
    ws.onopen!();
    const t = await p;
    expect(ws.binaryType).toBe('arraybuffer');
    const got: number[][] = [];
    t.onData = (d) => got.push([...d]);
    ws.onmessage!({ data: Uint8Array.of(1, 2).buffer });
    ws.onmessage!({ data: 'text is ignored' });
    expect(got).toEqual([[1, 2]]);
    t.write(Uint8Array.of(3));
    expect(ws.sent).toHaveLength(1);
    ws.readyState = 3;
    t.write(Uint8Array.of(4));
    expect(ws.sent).toHaveLength(1);
    const closed = vi.fn();
    t.onClose = closed;
    ws.onclose!({ reason: 'bye' });
    expect(closed).toHaveBeenCalledWith('bye');
    t.close();
    expect(ws.closed).toBe(true);
  });

  it('reports an unreachable relay without leaking the query', async () => {
    const p = connectRelay('wss://r/ssh?to=secret%3A22', undefined, WS);
    FakeWs.last.onerror!();
    await expect(p).rejects.toThrow(relayError('wss://r/ssh'));
    const q = connectRelay('wss://r/ssh?to=a', undefined, WS);
    FakeWs.last.onclose!({ reason: '' });
    await expect(q).rejects.toThrow('wss://r/ssh');
  });

  it('tags the failures with stable codes', async () => {
    const p = connectRelay('wss://r/ssh', undefined, WS);
    FakeWs.last.onerror!();
    await expect(p).rejects.toMatchObject({ code: 'relayUnreachable' });
    expect(() => relayUrl('https://r/ssh', 'a', 22)).toThrowError(expect.objectContaining({ code: 'relayScheme' }));
  });

  it('rejects when the browser refuses the address', async () => {
    await expect(connectRelay('wss://throws', undefined, WS)).rejects.toThrow('bad url');
  });

  it('closes a socket that is still connecting when the dial is given up, and leaves an open one alone', async () => {
    const ctl = new AbortController();
    const p = connectRelay('wss://r/ssh', ctl.signal, WS);
    ctl.abort();
    await expect(p).rejects.toThrow('Cancelled');
    expect(FakeWs.last.closed).toBe(true);
    const later = new AbortController();
    const q = connectRelay('wss://r/ssh', later.signal, WS);
    FakeWs.last.onopen!();
    await q;
    later.abort();
    expect(FakeWs.last.closed).toBe(false);
  });
});
