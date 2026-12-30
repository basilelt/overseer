import { afterEach, describe, expect, it, vi } from 'vitest';
import { SshError } from './errors';
import { MSG } from './kex';
import { MockServer, makeHostKey } from './mock-server';
import { CLIENT_ID, MAX_EARLY_BYTES, Transport } from './transport';
import type { HostKeyInfo, RawTransport } from './types';
import { Writer, utf8 } from './wire';

afterEach(() => vi.restoreAllMocks());

const settle = () => new Promise<void>((r) => setTimeout(r, 0));

function fakeRaw() {
  return {
    sent: [] as Uint8Array[],
    closed: false,
    onData: null as RawTransport['onData'],
    onClose: null as RawTransport['onClose'],
    write(d: Uint8Array) {
      this.sent.push(d);
    },
    close() {
      this.closed = true;
    },
  };
}

async function rig(verify: (i: HostKeyInfo) => Promise<boolean> = async () => true) {
  const server = new MockServer({ hostKey: await makeHostKey('ed25519'), authorized: [] });
  const t = new Transport(server.client, verify);
  return { server, t };
}

describe('Transport handshake', () => {
  it('drops a server that keeps sending while the host key is on screen', async () => {
    const asked = vi.fn(() => new Promise<boolean>(() => {}));
    const { server, t } = await rig(asked);
    const ready = t.start();
    server.start();
    await vi.waitFor(() => expect(asked).toHaveBeenCalled());
    const chunk = new Uint8Array(64 * 1024);
    for (let i = 0; i * chunk.length <= MAX_EARLY_BYTES; i++) server.client.onData?.(chunk);
    await expect(ready).rejects.toThrow('too much data before the key exchange ended');
    expect(t.isClosed).toBe(true);
  });

  it('sends its identification first and exposes the server one and the session id', async () => {
    const { server, t } = await rig();
    const ready = t.start();
    server.start();
    await ready;
    expect(t.serverId).toBe('SSH-2.0-mock');
    expect(t.sessionId).toBeInstanceOf(Uint8Array);
    expect(t.sessionId!.length).toBe(32);
    await vi.waitFor(() => expect(t.serverSigAlgs).toEqual(['ssh-ed25519', 'ecdsa-sha2-nistp256']));
    expect(CLIENT_ID).toBe('SSH-2.0-overseer-web');
    t.close();
  });

  it('hands the host key to the verifier before anything is trusted', async () => {
    const seen: HostKeyInfo[] = [];
    const { server, t } = await rig(async (i) => (seen.push(i), true));
    const ready = t.start();
    server.start();
    await ready;
    expect(seen).toHaveLength(1);
    expect(seen[0].algorithm).toBe('ssh-ed25519');
    expect(seen[0].fingerprint).toMatch(/^SHA256:/);
    t.close();
  });

  it('refuses a rejected host key with the host-key code and disconnects with the matching reason code', async () => {
    const { server, t } = await rig(async () => false);
    const ready = t.start();
    server.start();
    await expect(ready).rejects.toMatchObject({ code: 'host-key', message: expect.stringContaining('was rejected') });
    await vi.waitFor(() => expect(server.clientDisconnected).toContain('rejected'));
    expect(t.isClosed).toBe(true);
  });

  it('passes the error of a throwing verifier on unchanged', async () => {
    const boom = new SshError('host-key', 'changed on disk');
    const { server, t } = await rig(async () => {
      throw boom;
    });
    const ready = t.start();
    server.start();
    await expect(ready).rejects.toBe(boom);
    expect(t.isClosed).toBe(true);
  });

  it('disconnects with the host-key reason code when the verifier reports a changed key', async () => {
    const changed = Object.assign(new Error('changed'), { code: 'hostKeyChanged' });
    const { server, t } = await rig(async () => {
      throw changed;
    });
    const ready = t.start();
    server.start();
    await expect(ready).rejects.toBe(changed);
    await vi.waitFor(() => expect(server.clientDisconnected).toBe('changed'));
  });

  it('does not ask the verifier when the signature does not verify', async () => {
    const real = await makeHostKey('ed25519');
    const other = await makeHostKey('ed25519');
    const verify = vi.fn(async () => true);
    const server = new MockServer({ hostKey: { ...real, sign: other.sign }, authorized: [] });
    const t = new Transport(server.client, verify);
    const ready = t.start();
    server.start();
    await expect(ready).rejects.toMatchObject({ code: 'host-key' });
    expect(verify).not.toHaveBeenCalled();
  });
});

describe('Transport framing errors', () => {
  it('fails with a protocol error when the relay closes in the middle of the handshake', async () => {
    const raw = fakeRaw();
    const t = new Transport(raw, async () => true);
    const ready = t.start();
    raw.onData!(utf8('SSH-2.0-x\r\n'));
    raw.onClose!('relay closed');
    await expect(ready).rejects.toMatchObject({ code: 'protocol', message: 'relay closed' });
    expect(t.isClosed).toBe(true);
  });

  it('says the connection closed when no reason was given', async () => {
    const raw = fakeRaw();
    const t = new Transport(raw, async () => true);
    const ready = t.start();
    raw.onClose!();
    await expect(ready).rejects.toThrow('connection closed');
  });

  it('rejects a truncated packet when the stream ends', async () => {
    const raw = fakeRaw();
    const t = new Transport(raw, async () => true);
    const ready = t.start();
    raw.onData!(utf8('SSH-2.0-x\r\n'));
    raw.onData!(Uint8Array.of(0, 0, 1, 0, 8, 20));
    raw.onClose!();
    await expect(ready).rejects.toThrow('connection closed');
  });

  it('rejects a packet length no server would send, and closes the socket', async () => {
    const raw = fakeRaw();
    const t = new Transport(raw, async () => true);
    const ready = t.start();
    raw.onData!(utf8('SSH-2.0-x\r\n'));
    raw.onData!(Uint8Array.of(0x7f, 0xff, 0xff, 0xff, 1, 2, 3));
    await expect(ready).rejects.toThrow('invalid packet length');
    await settle();
    expect(raw.closed).toBe(true);
  });

  it('rejects SSH 1 servers, over-long identification lines and endless preambles', async () => {
    for (const [bytes, text] of [
      [utf8('SSH-1.5-old\n'), 'unsupported SSH protocol version'],
      [utf8(`SSH-2.0-${'a'.repeat(300)}\r\n`), 'identification too long'],
      [new Uint8Array(70000).fill(65), 'line too long'],
    ] as const) {
      const raw = fakeRaw();
      const t = new Transport(raw, async () => true);
      const ready = t.start();
      raw.onData!(bytes);
      await expect(ready).rejects.toThrow(text);
    }
  });

  it('ignores bytes that arrive after it closed', async () => {
    const raw = fakeRaw();
    const t = new Transport(raw, async () => true);
    const ready = t.start();
    raw.onClose!('gone');
    await expect(ready).rejects.toThrow('gone');
    const sent = raw.sent.length;
    raw.onData?.(utf8('SSH-2.0-x\r\n'));
    await settle();
    expect(raw.sent).toHaveLength(sent);
  });

  it('rejects an unexpected message in the middle of the key exchange', async () => {
    const raw = fakeRaw();
    const t = new Transport(raw, async () => true);
    const ready = t.start();
    raw.onData!(utf8('SSH-2.0-x\r\n'));
    const msg = new Writer().u32(12).u8(6).u8(MSG.IGNORE).u32(0).raw(new Uint8Array(6)).finish();
    raw.onData!(msg);
    await expect(ready).rejects.toThrow('did not begin with a key exchange');
  });
});

describe('Transport after the handshake', () => {
  async function up() {
    const r = await rig();
    const ready = r.t.start();
    r.server.start();
    await ready;
    return r;
  }

  it('rejects sends and waits once closed', async () => {
    const { t } = await up();
    t.close();
    await expect(t.send(Uint8Array.of(MSG.IGNORE))).rejects.toMatchObject({ code: 'closed' });
    await expect(t.next()).rejects.toMatchObject({ code: 'closed' });
  });

  it('closes once, tells the server and reports the reason to its owner', async () => {
    const { t, server } = await up();
    const reasons: string[] = [];
    t.onClose = (r) => reasons.push(r);
    t.close();
    t.close();
    t.disconnect(2, 'again');
    await vi.waitFor(() => expect(reasons).toEqual(['closed']));
    await vi.waitFor(() => expect(server.clientDisconnected).toBe('disconnected by user'));
  });

  it('fails a pending next() when the connection drops', async () => {
    const { t, server } = await up();
    const p = t.next();
    server.dropConnection('reset by peer');
    await expect(p).rejects.toMatchObject({ code: 'closed', message: 'reset by peer' });
  });

  it('forgets a cancelled wait so the next message goes to the handler', async () => {
    const { t, server } = await up();
    const got: number[] = [];
    t.onMessage = (p) => void got.push(p[0]);
    void t.next().catch(() => {});
    t.cancelNext();
    await server.sendPacket(Uint8Array.of(MSG.REQUEST_FAILURE));
    await vi.waitFor(() => expect(got).toEqual([MSG.REQUEST_FAILURE]));
    t.close();
  });

  it('answers a message nobody handles with UNIMPLEMENTED', async () => {
    const { t, server } = await up();
    await server.sendPacket(Uint8Array.of(77));
    await vi.waitFor(() => expect(server.log.some((l) => l.startsWith('unimplemented:'))).toBe(true));
    t.close();
  });

  it('reports a server disconnect with its reason', async () => {
    const { t, server } = await up();
    const closed = new Promise<string>((r) => (t.onClose = r));
    await server.sendPacket(new Writer().u8(MSG.DISCONNECT).u32(11).string('maintenance').string('').finish());
    expect(await closed).toBe('server disconnected: maintenance');
  });

  it('keeps ordering of concurrent sends', async () => {
    const { t, server } = await up();
    let replies = 0;
    t.onMessage = () => void replies++;
    const order: number[] = [];
    await Promise.all([1, 2, 3].map((n) => t.send(new Writer().u8(MSG.GLOBAL_REQUEST).string(`r${n}`).bool(true).finish()).then(() => order.push(n))));
    expect(order).toEqual([1, 2, 3]);
    await vi.waitFor(() => expect(replies).toBe(3));
    expect(server.closed).toBe(false);
    t.close();
  });
});
