import { afterEach, describe, expect, it, vi } from 'vitest';
import { Buffered, concat, utf8 } from '../web/bytes';
import { MAX_EVENT, SseParser, openSse } from '../web/http';
import { FakeProxy, pair, type Handler } from '../web/mock-server';
import { DATA, MAX_PAYLOAD, Mux, encode, type ByteChannel } from '../web/mux';
import { connectMock, type Connected } from '../web/ssh/mock-server';
import type { MockChannel } from '../web/ssh/mock-server';
import type { SshChannel } from '../web/ssh/types';

const EVENT = JSON.stringify({ type: 'line', id: 'l1', payload: 'x'.repeat(160) });

function feed(count: number): Handler {
  return (req) =>
    req.path === '/v1/events'
      ? {
          keep: (push, end) => {
            for (let i = 0; i < count; i++) push(`id: ${i}\ndata: ${EVENT}\n\n`);
            end();
          },
        }
      : undefined;
}

interface Run {
  events: number;
  parsed: number;
  frames: number;
  peakInput: number;
  leftover: number;
}

async function overPair(count: number): Promise<Run> {
  const [client, server] = pair();
  new FakeProxy(server, feed(count));
  let frames = 0;
  const write = client.write.bind(client);
  client.write = (d) => (frames++, write(d));
  const mux = new Mux(client);
  const parser = new SseParser();
  const push = parser.push.bind(parser);
  let parsed = 0;
  parser.push = (b) => (parsed++, push(b));
  let events = 0;
  let peakInput = 0;
  const done = new Promise<void>((r) =>
    void openSse(
      mux,
      undefined,
      () => {
        events++;
        peakInput = Math.max(peakInput, (mux as unknown as { input: { length: number } }).input.length);
      },
      () => r(),
      undefined,
      parser,
    ),
  );
  await done;
  await new Promise((r) => setTimeout(r, 0));
  mux.close();
  return { events, parsed, frames, peakInput, leftover: (parser as unknown as { buf: string }).buf.length };
}

describe('SSE over the mux', () => {
  it('does work proportional to the traffic: one parse and a bounded number of frames per event, 1x vs 10x', async () => {
    const base = await overPair(0);
    const one = await overPair(600);
    const ten = await overPair(6000);
    expect(one.events).toBe(600);
    expect(ten.events).toBe(6000);
    expect(ten.parsed / one.parsed).toBeGreaterThan(9);
    expect(ten.parsed / one.parsed).toBeLessThan(11);
    const grants = (r: Run) => r.frames - base.frames;
    expect(grants(one)).toBeGreaterThan(2);
    expect(grants(ten) / grants(one)).toBeGreaterThan(8);
    expect(grants(ten) / grants(one)).toBeLessThan(12);
  });

  it('leaves nothing behind in the parser once the stream ended', async () => {
    expect((await overPair(2000)).leftover).toBe(0);
  });

  it('keeps the receive buffer below one frame however much arrives, with frames cut at SSH packet size', async () => {
    const peaks: number[] = [];
    const takes: number[] = [];
    for (const count of [200, 2000]) {
      const frame = (i: number) => encode(DATA, 1, utf8(`id: ${i}\ndata: ${EVENT}\n\n`));
      const all = concat(...Array.from({ length: count }, (_, i) => frame(i)));
      const ch: ByteChannel = { onData: null, onClose: null, write: async () => {}, close: () => {} };
      const mux = new Mux(ch);
      const input = (mux as unknown as { input: { length: number } }).input;
      const take = vi.spyOn(Buffered.prototype, 'take');
      let peak = 0;
      for (let at = 0; at < all.length; at += 32_768) {
        ch.onData!(all.subarray(at, at + 32_768));
        peak = Math.max(peak, input.length);
      }
      peaks.push(peak);
      takes.push(take.mock.calls.length);
      mux.close();
      take.mockRestore();
    }
    expect(peaks[1]).toBeLessThan(MAX_PAYLOAD + 9);
    expect(peaks[1]).toBeLessThanOrEqual(peaks[0] + 9 + 512);
    expect(takes[1] / takes[0]).toBeGreaterThan(9);
    expect(takes[1] / takes[0]).toBeLessThan(11);
  });

  it('grants window back in steps instead of per byte', async () => {
    const base = await overPair(0);
    const ten = await overPair(2000);
    const bytes = 2000 * (EVENT.length + 24);
    expect(ten.frames - base.frames).toBeLessThanOrEqual(Math.ceil(bytes / 32_768) + 1);
  });

  it('closes the stream instead of buffering an event that never ends', async () => {
    const [client, server] = pair();
    new FakeProxy(server, (req) =>
      req.path === '/v1/events'
        ? {
            keep: (push) => {
              const junk = 'x'.repeat(16_384);
              for (let i = 0; i < 300; i++) push(`data: ${junk}`);
            },
          }
        : undefined,
    );
    const mux = new Mux(client);
    const parser = new SseParser();
    const ended = new Promise<boolean>((r) => void openSse(mux, undefined, () => {}, r, undefined, parser));
    expect(await ended).toBe(false);
    expect((parser as unknown as { buf: string }).buf.length).toBeLessThanOrEqual(MAX_EVENT + MAX_PAYLOAD);
    mux.close();
  });
});

describe('SSE over a real SSH channel', () => {
  let open: Connected | null = null;
  afterEach(() => {
    open?.session.close();
    open = null;
    vi.restoreAllMocks();
  });

  function asServerChannel(ch: MockChannel): ByteChannel {
    const b: ByteChannel = {
      onData: null,
      onClose: null,
      write: (d) => ch.send(d),
      close: () => void ch.close(),
    };
    ch.onData = (d) => b.onData?.(d);
    return b;
  }

  async function sshRun(count: number) {
    const handler = feed(count);
    const c = await connectMock({
      onExec: (_cmd, ch) => {
        const side = asServerChannel(ch);
        void side.write(utf8('SB:MUX 1\n'));
        new FakeProxy(side, handler);
      },
    });
    open = c;
    const real = crypto.subtle.decrypt.bind(crypto.subtle);
    let decrypts = 0;
    vi.spyOn(crypto.subtle, 'decrypt').mockImplementation((a, k, d) => (decrypts++, real(a, k, d)));
    const ch = (await c.session.exec('proxy')) as SshChannel;
    const banner = new Promise<Uint8Array>((r) => (ch.onData = r));
    await banner;
    const mux = new Mux(ch as unknown as ByteChannel);
    let events = 0;
    const done = new Promise<void>((r) => void openSse(mux, undefined, () => events++, () => r()));
    await done;
    const base = decrypts;
    mux.close();
    c.session.close();
    open = null;
    vi.restoreAllMocks();
    return { events, decrypts: base };
  }

  it('decrypts once per packet: work grows with the traffic, not faster, 1x vs 10x', async () => {
    const one = await sshRun(100);
    const ten = await sshRun(1000);
    expect(one.events).toBe(100);
    expect(ten.events).toBe(1000);
    expect(one.decrypts).toBeGreaterThan(0);
    expect(ten.decrypts / one.decrypts).toBeLessThan(11);
  });
});

