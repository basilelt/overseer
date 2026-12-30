import { describe, expect, it, vi } from 'vitest';
import { concat, text, utf8 } from './bytes';
import { BINARY, FrameReader, PING_OP, TEXT, encodeFrame, openWs } from './wsframe';
import { Mux } from './mux';
import { FakeProxy, pair, type Handler, type ServerWs } from './mock-server';

const MASK = Uint8Array.of(1, 2, 3, 4);

function unmask(frame: Uint8Array): { op: number; payload: Uint8Array } {
  const op = frame[0] & 15;
  let len = frame[1] & 127;
  let at = 2;
  if (len === 126) {
    len = (frame[2] << 8) | frame[3];
    at = 4;
  } else if (len === 127) {
    len = Number(new DataView(frame.buffer, frame.byteOffset).getBigUint64(2));
    at = 10;
  }
  const mask = frame.subarray(at, at + 4);
  return { op, payload: frame.subarray(at + 4, at + 4 + len).map((b, i) => b ^ mask[i & 3]) };
}

const server = (op: number, payload: Uint8Array, fin = true) => concat(Uint8Array.of((fin ? 0x80 : 0) | op, payload.length), payload);
const flush = () => new Promise((r) => setTimeout(r, 0));

describe('encodeFrame', () => {
  it.each([5, 125, 126, 65_535, 65_536, 200_000])('masks a %i byte payload and keeps it readable', (n) => {
    const payload = new Uint8Array(n).map((_, i) => i % 251);
    const f = encodeFrame(BINARY, payload, MASK);
    expect(f[1] & 0x80).toBe(0x80);
    expect(unmask(f).payload).toEqual(payload);
  });

  it('uses a random mask by default', () => {
    const spy = vi.spyOn(crypto, 'getRandomValues');
    encodeFrame(TEXT, utf8('x'));
    expect(spy).toHaveBeenCalled();
  });
});

describe('FrameReader', () => {
  it('reads frames split anywhere and joins fragments', () => {
    const r = new FrameReader();
    const bytes = concat(server(TEXT, utf8('he'), false), server(0, utf8('llo')), server(PING_OP, utf8('p')), server(BINARY, Uint8Array.of(9)));
    const out = [...bytes].flatMap((b) => r.push(Uint8Array.of(b)));
    expect(out.map((f) => [f.op, text(f.payload)])).toEqual([
      [TEXT, 'hello'],
      [PING_OP, 'p'],
      [BINARY, '\t'],
    ]);
  });

  it('reads 16 and 64 bit lengths', () => {
    const r = new FrameReader();
    const p = new Uint8Array(300).fill(7);
    const head = Uint8Array.of(0x82, 126, 300 >> 8, 300 & 255);
    expect(r.push(concat(head, p))[0].payload).toHaveLength(300);
    const big = new Uint8Array(10);
    big[0] = 0x82;
    big[1] = 127;
    new DataView(big.buffer).setBigUint64(2, 70_000n);
    expect(r.push(concat(big, new Uint8Array(70_000)))[0].payload).toHaveLength(70_000);
  });

  it('rejects masked frames and absurd lengths', () => {
    expect(() => new FrameReader().push(Uint8Array.of(0x81, 0x81, 0, 0, 0, 0, 0))).toThrow('masked');
    const big = new Uint8Array(10);
    big[0] = 0x82;
    big[1] = 127;
    new DataView(big.buffer).setBigUint64(2, 1n << 40n);
    expect(() => new FrameReader().push(big)).toThrow('too large');
  });

  it('reads masked frames from a client and refuses unmasked ones', () => {
    const f = encodeFrame(TEXT, utf8('hi'), MASK);
    expect(text(new FrameReader(true).push(f)[0].payload)).toBe('hi');
    expect(() => new FrameReader(true).push(server(TEXT, utf8('x')))).toThrow('unmasked');
  });

  it('bounds a fragmented message as a whole', () => {
    const r = new FrameReader();
    const part = (op: number) => concat(Uint8Array.of(op, 126, 0xff, 0xff), new Uint8Array(65535));
    expect(() => {
      r.push(part(TEXT));
      for (let i = 0; i < 300; i++) r.push(part(0));
    }).toThrow('message too large');
  });

  it('hands back leftover bytes', () => {
    const r = new FrameReader();
    r.push(Uint8Array.of(0x81));
    expect([...r.rest()]).toEqual([0x81]);
  });
});

describe('openWs', () => {
  function setup(handler: Handler) {
    const [client, srv] = pair();
    const proxy = new FakeProxy(srv, handler);
    return { mux: new Mux(client), proxy };
  }

  it('upgrades, exchanges binary and text frames and closes', async () => {
    let ws!: ServerWs;
    const got: [number, string][] = [];
    const { mux } = setup((req) => ({
      upgrade: (w) => {
        ws = w;
        w.onMessage = (op, d) => got.push([op, text(d)]);
        expect(req.path).toBe('/v1/terms/t1/io');
        expect(req.headers.get('upgrade')).toBe('websocket');
        w.send(utf8('scrollback'));
      },
    }));
    const msgs: string[] = [];
    const closed = vi.fn();
    const client = await openWs(mux, '/v1/terms/t1/io', { onMessage: (b) => msgs.push(text(b)), onClose: closed });
    await flush();
    expect(msgs).toEqual(['scrollback']);
    client.send(utf8('ls\r'));
    client.send('{"resize":1}');
    await flush();
    expect(got).toEqual([
      [BINARY, 'ls\r'],
      [TEXT, '{"resize":1}'],
    ]);
    ws.send('text frame');
    await flush();
    expect(msgs.at(-1)).toBe('text frame');
    client.close();
    expect(closed).toHaveBeenCalledTimes(1);
    client.send(utf8('late'));
    mux.close();
  });

  it('closes when the server sends a close frame', async () => {
    let ws!: ServerWs;
    const { mux } = setup(() => ({ upgrade: (w) => (ws = w) }));
    const closed = vi.fn();
    await openWs(mux, '/io', { onMessage: () => {}, onClose: closed });
    await flush();
    ws.close();
    await flush();
    expect(closed).toHaveBeenCalledTimes(1);
    mux.close();
  });

  it('rejects with the daemon message when the upgrade is refused', async () => {
    const { mux } = setup(() => ({ status: 404, body: '{"error":"no such term"}' }));
    await expect(openWs(mux, '/v1/terms/x/io', { onMessage: () => {}, onClose: () => {} })).rejects.toThrow('no such term');
    mux.close();
  });

  it('rejects with the status when the refusal has no message', async () => {
    const { mux } = setup(() => ({ status: 500, body: 'oops' }));
    await expect(openWs(mux, '/io', { onMessage: () => {}, onClose: () => {} })).rejects.toThrow('HTTP 500');
    mux.close();
  });

  it('closes when the link dies', async () => {
    const [client, srv] = pair();
    new FakeProxy(srv, () => ({ upgrade: () => {} }));
    const mux = new Mux(client);
    const closed = vi.fn();
    await openWs(mux, '/io', { onMessage: () => {}, onClose: closed });
    mux.close();
    expect(closed).toHaveBeenCalled();
  });
});
