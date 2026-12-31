import { afterEach, describe, expect, it, vi } from 'vitest';
import { MSG } from './kex';
import { connectMock, echoExec, type Connected } from './mock-server';
import { Writer } from './wire';

let open: Connected | null = null;
afterEach(() => {
  open?.session.close();
  open = null;
  vi.useRealTimers();
  vi.restoreAllMocks();
});

function bytes(ch: { onData?: ((d: Uint8Array) => void) | null }, n: number): Promise<number[]> {
  const got: number[] = [];
  return new Promise((resolve) => {
    ch.onData = (d) => {
      got.push(...d);
      if (got.length >= n) resolve(got);
    };
  });
}

async function start(opts: Parameters<typeof connectMock>[0] = { onExec: echoExec }, client: Parameters<typeof connectMock>[1] = {}): Promise<Connected> {
  open = await connectMock(opts, client);
  return open;
}

describe('Connection exec', () => {
  it('opens a session channel, runs the command and gives back a working channel', async () => {
    const c = await start();
    const ch = await c.session.exec('cat');
    const got = bytes(ch, 3);
    await ch.write(Uint8Array.of(1, 2, 3));
    expect(await got).toEqual([1, 2, 3]);
    expect(c.server.log.some((l) => l.includes('cat'))).toBe(true);
  });

  it('rejects with the channel code when the server refuses to open a channel', async () => {
    const c = await start({ refuseOpen: true });
    await expect(c.session.exec('x')).rejects.toMatchObject({ code: 'channel', message: expect.stringContaining('refused to open') });
  });

  it('rejects with the channel code when the server refuses the command, and leaves the session usable', async () => {
    const c = await start({ refuseExec: true });
    await expect(c.session.exec('x')).rejects.toMatchObject({ code: 'channel', message: expect.stringContaining('refused to run') });
    await expect(c.session.exec('y')).rejects.toMatchObject({ code: 'channel' });
  });

  it('rejects an exec on a closed session', async () => {
    const c = await start();
    const closed = new Promise<string | undefined>((r) => (c.session.onClose = r));
    c.session.close();
    await closed;
    await expect(c.session.exec('x')).rejects.toMatchObject({ code: 'closed', message: 'connection closed' });
  });

  it('fails an exec that is waiting for the server when the relay closes mid-open', async () => {
    const c = await start({ onExec: () => {} });
    const p = c.session.exec('slow');
    const closed = new Promise<string | undefined>((r) => (c.session.onClose = r));
    c.server.dropConnection('relay closed');
    await expect(p).rejects.toMatchObject({ code: 'closed', message: 'relay closed' });
    expect(await closed).toBe('relay closed');
  });

  it('tells every open channel when the connection goes away', async () => {
    const c = await start();
    const a = await c.session.exec('a');
    const b = await c.session.exec('b');
    const closed = vi.fn();
    const both = Promise.all([a, b].map((ch) => new Promise<void>((r) => (ch.onClose = () => (closed(), r())))));
    c.server.dropConnection('reset');
    await both;
    expect(closed).toHaveBeenCalledTimes(2);
  });

  it('reports close exactly once', async () => {
    const c = await start();
    const closed = vi.fn();
    const first = new Promise<void>((r) => (c.session.onClose = (why) => (closed(why), r())));
    c.server.dropConnection('x');
    await first;
    expect(closed).toHaveBeenCalledWith('x');
    c.server.dropConnection('y');
    c.session.close();
    await new Promise((r) => setTimeout(r, 0));
    expect(closed).toHaveBeenCalledTimes(1);
  });
});

describe('Connection server-initiated traffic', () => {
  it('refuses channels the server opens', async () => {
    const c = await start();
    await c.server.sendPacket(new Writer().u8(MSG.CHANNEL_OPEN).string('x11').u32(7).u32(1024).u32(1024).finish());
    await c.server.logged((log) => log.some((l) => l.includes(`msg:${MSG.CHANNEL_OPEN_FAILURE}`)));
  });

  it('ignores replies and data for channels it does not know', async () => {
    const c = await start();
    for (const p of [
      new Writer().u8(MSG.CHANNEL_OPEN_CONFIRMATION).u32(99).u32(0).u32(1024).u32(1024).finish(),
      new Writer().u8(MSG.CHANNEL_OPEN_FAILURE).u32(99).u32(1).string('no').string('').finish(),
      new Writer().u8(MSG.CHANNEL_SUCCESS).u32(99).finish(),
      new Writer().u8(MSG.CHANNEL_DATA).u32(99).string(new Uint8Array(4)).finish(),
      new Writer().u8(MSG.CHANNEL_EOF).u32(99).finish(),
      new Writer().u8(MSG.CHANNEL_CLOSE).u32(99).finish(),
    ])
      await c.server.sendPacket(p);
    const ch = await c.session.exec('still works');
    const got = bytes(ch, 1);
    await ch.write(Uint8Array.of(9));
    expect(await got).toEqual([9]);
  });

  it('answers unknown messages with UNIMPLEMENTED', async () => {
    const c = await start();
    await c.server.sendPacket(Uint8Array.of(77));
    await c.server.logged((log) => log.some((l) => l.startsWith('unimplemented:')));
  });

  it('answers a global request that wants a reply with failure', async () => {
    const c = await start();
    await c.server.sendPacket(new Writer().u8(MSG.GLOBAL_REQUEST).string('tcpip-forward').bool(true).finish());
    await c.server.logged((log) => log.includes(`msg:${MSG.REQUEST_FAILURE}`));
  });
});

describe('Connection keepalive', () => {
  const pings = (c: Connected) => c.server.log.filter((l) => l === 'global:keepalive@openssh.com').length;

  it('pings on the interval and stays up while the server answers', async () => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval'] });
    const c = await start({}, { keepAliveMs: 1000 });
    const closed = vi.fn();
    c.session.onClose = closed;
    for (const n of [1, 2, 3]) {
      vi.advanceTimersByTime(1000);
      await vi.waitFor(() => expect(pings(c)).toBe(n));
      // The server logs a ping before its answer is back, and the next interval would find it unanswered.
      await vi.waitFor(() => expect(c.session).toMatchObject({ keepAliveOutstanding: false }));
    }
    expect(closed).not.toHaveBeenCalled();
    c.session.close();
    await vi.waitFor(() => expect(vi.getTimerCount()).toBe(0));
  });

  it('drops the connection when a keepalive goes unanswered', async () => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval'] });
    const c = await start({ silentKeepalive: true }, { keepAliveMs: 1000 });
    const closed = new Promise<string | undefined>((r) => (c.session.onClose = r));
    vi.advanceTimersByTime(1000);
    await vi.waitFor(() => expect(pings(c)).toBe(1));
    vi.advanceTimersByTime(1000);
    expect(await closed).toBe('keepalive timeout');
  });

  it('starts no timer when no keepalive is configured', async () => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval'] });
    const c = await start();
    expect(vi.getTimerCount()).toBe(0);
    c.session.close();
  });
});
