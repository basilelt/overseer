import { afterEach, describe, expect, it, vi } from 'vitest';
import { INITIAL_WINDOW } from './channel';
import { connectMock, echoExec, type Connected } from './mock-server';
import { MSG } from './kex';
import type { SshChannel } from './types';
import { Writer } from './wire';

let open: Connected | null = null;
afterEach(() => {
  open?.session.close();
  open = null;
  vi.restoreAllMocks();
});

async function start(opts: Parameters<typeof connectMock>[0] = { onExec: echoExec }): Promise<Connected> {
  open = await connectMock(opts);
  return open;
}

function collect(ch: SshChannel) {
  const out = { data: [] as number[], err: [] as number[], eof: false, closed: false, status: undefined as number | undefined };
  ch.onData = (d) => out.data.push(...d);
  ch.onStderr = (d) => out.err.push(...d);
  ch.onEof = () => (out.eof = true);
  ch.onClose = (s) => {
    out.closed = true;
    out.status = s;
  };
  return out;
}

describe('exec', () => {
  it('exchanges data both ways and ends with EOF, exit status and close', async () => {
    const c = await start();
    const ch = await c.session.exec('cat');
    const out = collect(ch);
    await ch.write(new TextEncoder().encode('hello'));
    await vi.waitFor(() => expect(out.data).toEqual(Array.from(new TextEncoder().encode('hello'))));
    ch.sendEof();
    await vi.waitFor(() => expect(out.closed).toBe(true));
    expect(out.eof).toBe(true);
    expect(out.status).toBe(0);
    expect(c.server.log).toContain('exec:cat');
  });

  it('keeps stderr apart and reports a non-zero exit status', async () => {
    const c = await start({
      onExec: (_cmd, ch) => {
        void ch.send(new TextEncoder().encode('out'));
        void ch.send(new TextEncoder().encode('err'), true);
        void ch.exit(3).then(() => ch.eof()).then(() => ch.close());
      },
    });
    const ch = await c.session.exec('fail');
    const out = collect(ch);
    await vi.waitFor(() => expect(out.closed).toBe(true));
    expect(String.fromCharCode(...out.data)).toBe('out');
    expect(String.fromCharCode(...out.err)).toBe('err');
    expect(out.status).toBe(3);
  });

  it('delivers output that arrives before the handlers are attached', async () => {
    const c = await start({
      onExec: (_cmd, ch) => {
        void ch.send(new Uint8Array([1, 2, 3]));
        void ch.send(new Uint8Array([9]), true);
        void ch.eof().then(() => ch.exit(0)).then(() => ch.close());
      },
    });
    const ch = await c.session.exec('x');
    await vi.waitFor(() => expect(c.server.channels.size).toBe(1));
    await new Promise((r) => setTimeout(r, 30));
    const out = collect(ch);
    expect(out.data).toEqual([1, 2, 3]);
    expect(out.err).toEqual([9]);
    expect(out.eof).toBe(true);
    await vi.waitFor(() => expect(out.closed).toBe(true));
  });

  it('rejects when the server refuses the channel or the command', async () => {
    const a = await start({ refuseOpen: true });
    await expect(a.session.exec('x')).rejects.toThrow('no sessions today');
    a.session.close();
    const b = await start({ refuseExec: true });
    await expect(b.session.exec('x')).rejects.toThrow('refused to run the command');
  });

  it('runs several commands at once on separate channels', async () => {
    const c = await start();
    const [a, b] = await Promise.all([c.session.exec('a'), c.session.exec('b')]);
    const oa = collect(a);
    const ob = collect(b);
    await a.write(Uint8Array.of(1));
    await b.write(Uint8Array.of(2));
    await vi.waitFor(() => expect([oa.data, ob.data]).toEqual([[1], [2]]));
  });

  it('refuses writes after the channel closes or EOF was sent', async () => {
    const c = await start();
    const ch = await c.session.exec('cat');
    collect(ch);
    ch.sendEof();
    ch.sendEof();
    await expect(ch.write(Uint8Array.of(1))).rejects.toThrow('channel closed');
    const other = await c.session.exec('cat');
    const out = collect(other);
    other.close();
    other.close();
    await expect(other.write(Uint8Array.of(1))).rejects.toThrow('channel closed');
    await vi.waitFor(() => expect(out.closed).toBe(true));
  });

  it('reports a late close handler that was attached after the channel ended', async () => {
    const c = await start({ onExec: (_c, ch) => void ch.close() });
    const ch = await c.session.exec('x');
    await new Promise((r) => setTimeout(r, 30));
    const closed = vi.fn();
    ch.onClose = closed;
    expect(closed).toHaveBeenCalledOnce();
  });
});

describe('flow control', () => {
  it('splits writes at the peer packet size and stops at the peer window until it grows', async () => {
    const c = await start({ window: 1000, maxPacket: 300, manualWindow: true, onExec: () => {} });
    const ch = await c.session.exec('sink');
    const data = new Uint8Array(3000).fill(7);
    let done = false;
    const p = ch.write(data).then(() => (done = true));
    const server = c.server.channels.get(0)!;
    await vi.waitFor(() => expect(server.received).toBe(1000));
    await new Promise((r) => setTimeout(r, 30));
    expect(done).toBe(false);
    expect(server.received).toBe(1000);
    expect(server.biggest).toBe(300);
    await server.grant(500);
    await vi.waitFor(() => expect(server.received).toBe(1500));
    await server.grant(1500);
    await p;
    await vi.waitFor(() => expect(server.received).toBe(3000));
    expect(server.biggest).toBe(300);
  });

  it('keeps ordering across concurrent writes', async () => {
    const got: number[] = [];
    const c = await start({
      onExec: (_c, ch) => {
        ch.onData = (d) => got.push(...d);
      },
    });
    const ch = await c.session.exec('sink');
    await Promise.all([ch.write(new Uint8Array(40000).fill(1)), ch.write(new Uint8Array(40000).fill(2))]);
    await vi.waitFor(() => expect(got).toHaveLength(80000));
    expect(got.indexOf(2)).toBe(40000);
    expect(got.lastIndexOf(1)).toBe(39999);
  });

  it('fails a blocked write when the channel closes', async () => {
    const c = await start({ window: 10, manualWindow: true, onExec: () => {} });
    const ch = await c.session.exec('sink');
    const p = ch.write(new Uint8Array(100));
    const failed = expect(p).rejects.toThrow('channel closed');
    await vi.waitFor(() => expect(c.server.channels.get(0)!.received).toBe(10));
    ch.close();
    await failed;
  });

  it('fails a blocked write when the connection drops', async () => {
    const c = await start({ window: 10, manualWindow: true, onExec: () => {} });
    const ch = await c.session.exec('sink');
    const p = ch.write(new Uint8Array(100));
    const failed = expect(p).rejects.toThrow('channel closed');
    await vi.waitFor(() => expect(c.server.channels.get(0)!.received).toBe(10));
    c.server.dropConnection('gone');
    await failed;
  });

  it('receives 5 MiB, granting window back so the server never stalls', async () => {
    const total = 5 * 1024 * 1024;
    const c = await start({
      onExec: (_c, ch) => {
        void ch.send(new Uint8Array(total).fill(9)).then(() => ch.eof());
      },
    });
    const adjusts: number[] = [];
    const ch = await c.session.exec('big');
    let n = 0;
    ch.onData = (d) => (n += d.length);
    const orig = c.server.channels.get(0)!;
    const watch = setInterval(() => adjusts.push(orig.window), 5);
    await vi.waitFor(() => expect(n).toBe(total), { timeout: 20000 });
    clearInterval(watch);
    expect(Math.max(...adjusts)).toBeLessThanOrEqual(INITIAL_WINDOW + total);
  });

  it('sends 5 MiB without exceeding the server window', async () => {
    const total = 5 * 1024 * 1024;
    const c = await start({ window: 64 * 1024, onExec: () => {} });
    const ch = await c.session.exec('sink');
    await ch.write(new Uint8Array(total).fill(1));
    await vi.waitFor(() => expect(c.server.channels.get(0)!.received).toBe(total));
  }, 20000);

  it('ignores extended data of unknown types and traffic for unknown channels', async () => {
    const c = await start({ onExec: () => {} });
    const ch = await c.session.exec('x');
    const out = collect(ch);
    const id = c.server.channels.get(0)!.clientId;
    await c.server.sendPacket(new Writer().u8(MSG.CHANNEL_EXTENDED_DATA).u32(id).u32(7).string(Uint8Array.of(1)).finish());
    await c.server.sendPacket(new Writer().u8(MSG.CHANNEL_DATA).u32(99).string(Uint8Array.of(1)).finish());
    await c.server.sendPacket(new Writer().u8(MSG.CHANNEL_REQUEST).u32(id).string('exit-signal').bool(true).string('KILL').bool(false).string('').string('').finish());
    await c.server.sendPacket(new Writer().u8(MSG.CHANNEL_DATA).u32(id).string(Uint8Array.of(5)).finish());
    await vi.waitFor(() => expect(out.data).toEqual([5]));
    expect(out.err).toEqual([]);
    await vi.waitFor(() => expect(c.server.log).toContain(`msg:${MSG.CHANNEL_FAILURE}`));
  });
});

describe('perf', () => {
  async function encryptsFor(bytes: number): Promise<number> {
    const c = await start({ onExec: () => {} });
    const ch = await c.session.exec('sink');
    const real = crypto.subtle.encrypt.bind(crypto.subtle);
    let calls = 0;
    vi.spyOn(crypto.subtle, 'encrypt').mockImplementation((a, k, d) => {
      calls++;
      return real(a, k, d);
    });
    const before = calls;
    await ch.write(new Uint8Array(bytes).fill(1));
    await vi.waitFor(() => expect(c.server.channels.get(0)!.received).toBe(bytes));
    const used = calls - before;
    c.session.close();
    open = null;
    vi.restoreAllMocks();
    return used;
  }

  it('does work proportional to the data: one AES-GCM call per packet, in both directions', async () => {
    const unit = 64 * 1024;
    const one = await encryptsFor(unit);
    const ten = await encryptsFor(unit * 10);
    expect(one).toBeGreaterThanOrEqual(2);
    expect(ten / one).toBeGreaterThan(9);
    expect(ten / one).toBeLessThan(11);
  });

  it('decrypts once per received packet', async () => {
    const real = crypto.subtle.decrypt.bind(crypto.subtle);
    const counts: number[] = [];
    for (const mult of [0, 1, 10]) {
      const c = await start({
        onExec: (_c, ch) => {
          void ch.send(new Uint8Array(mult * 64 * 1024));
        },
      });
      let calls = 0;
      vi.spyOn(crypto.subtle, 'decrypt').mockImplementation((a, k, d) => {
        calls++;
        return real(a, k, d);
      });
      const ch = await c.session.exec('src');
      let n = 0;
      ch.onData = (d) => (n += d.length);
      await vi.waitFor(() => expect(n).toBe(mult * 64 * 1024));
      counts.push(calls);
      c.session.close();
      open = null;
      vi.restoreAllMocks();
    }
    const ratio = (counts[2] - counts[0]) / (counts[1] - counts[0]);
    expect(ratio).toBeGreaterThan(9);
    expect(ratio).toBeLessThan(11);
  });
});
