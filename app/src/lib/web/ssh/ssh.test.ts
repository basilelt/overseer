import { afterEach, beforeAll, describe, expect, it, vi } from 'vitest';
import { SshError } from './errors';
import { generateKey, signingKeyOf } from './keys';
import { MSG } from './kex';
import { MockServer, connectMock, makeHostKey, type HostKind } from './mock-server';
import { sshConnect } from './ssh';
import type { RawTransport, SigningKey } from './types';
import { Writer, utf8 } from './wire';

afterEach(() => {
  vi.restoreAllMocks();
  vi.useRealTimers();
});

const settle = () => new Promise<void>((r) => setTimeout(r, 0));

async function until(done: () => boolean, what = 'condition') {
  for (let i = 0; i < 20_000; i++) {
    if (done()) return;
    await settle();
  }
  throw new Error(`never reached: ${what}`);
}

async function answered(c: { server: MockServer }, n: number) {
  await until(() => c.server.log.filter((l) => l === 'answered').length === n);
  const before = c.server.log.filter((l) => l.startsWith('unimplemented:')).length;
  await c.server.sendPacket(Uint8Array.of(77));
  await until(() => c.server.log.filter((l) => l.startsWith('unimplemented:')).length > before);
}

function fakeRaw() {
  const t = {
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
  return t;
}

let fakeKey: SigningKey;

beforeAll(async () => {
  fakeKey = signingKeyOf(await generateKey());
});

function connectFake(raw: ReturnType<typeof fakeRaw>) {
  return sshConnect(raw, { user: 'u', key: fakeKey, verifyHostKey: async () => true });
}

describe('handshake and host keys', () => {
  it.each<HostKind>(['ed25519', 'ecdsa', 'rsa-sha2-512', 'rsa-sha2-256'])('connects to a server with a %s host key and reports its fingerprint', async (kind) => {
    const hostKey = await makeHostKey(kind);
    const seen: { algorithm: string; blob: Uint8Array }[] = [];
    const c = await connectMock({ hostKey }, { verify: (i) => (seen.push(i), true) });
    expect(seen[0].algorithm).toBe(hostKey.algorithm);
    expect(Array.from(seen[0].blob)).toEqual(Array.from(hostKey.blob));
    expect(c.fingerprints[0]).toMatch(/^SHA256:[A-Za-z0-9+/]{43}$/);
    c.session.close();
  });

  it('tolerates banner lines before the server identification', async () => {
    const c = await connectMock({ banner: 'Welcome\r\nAuthorized use only\r\n' });
    expect(c.server.log).toContain('auth:tester:publickey');
    c.session.close();
  });

  it('rejects the connection and tells the server why when the host key is refused', async () => {
    const hostKey = await makeHostKey('ed25519');
    const clientKey = await generateKey();
    const server = new MockServer({ hostKey, authorized: [clientKey.publicKeyBlob] });
    const p = sshConnect(server.client, { user: 'u', key: signingKeyOf(clientKey), verifyHostKey: async () => false });
    server.start();
    await expect(p).rejects.toMatchObject({ code: 'host-key', message: expect.stringContaining('was rejected') });
    await until(() => server.clientDisconnected !== null);
    expect(server.clientDisconnected).toContain('rejected');
    expect(server.log.some((l) => l.startsWith('auth:'))).toBe(false);
  });

  it('never asks the user about a host key whose signature is wrong', async () => {
    const real = await makeHostKey('ed25519');
    const other = await makeHostKey('ed25519');
    const verify = vi.fn(() => true);
    await expect(connectMock({ hostKey: { ...real, sign: other.sign } }, { verify })).rejects.toMatchObject({ code: 'host-key' });
    expect(verify).not.toHaveBeenCalled();
  });

  it('rejects a host key that does not match the negotiated algorithm', async () => {
    const ed = await makeHostKey('ed25519');
    const ec = await makeHostKey('ecdsa');
    await expect(connectMock({ hostKey: { ...ec, algorithm: 'ssh-ed25519' } })).rejects.toMatchObject({ code: 'host-key' });
    expect(ed.algorithm).toBe('ssh-ed25519');
  });

  it('names what the server lacks when no cipher matches', async () => {
    await expect(connectMock({ kexOverride: { cipher: ['aes128-ctr'] } })).rejects.toThrow(/no compatible cipher/);
  });

  it('explains a runtime without X25519', async () => {
    const real = crypto.subtle.generateKey.bind(crypto.subtle);
    vi.spyOn(crypto.subtle, 'generateKey').mockImplementation(((alg: AlgorithmIdentifier, ...rest: unknown[]) => {
      if ((alg as { name: string }).name === 'X25519') return Promise.reject(new Error('nope'));
      return (real as (...a: unknown[]) => Promise<unknown>)(alg, ...rest);
    }) as typeof crypto.subtle.generateKey);
    await expect(connectMock()).rejects.toThrow('does not support X25519');
  });
});

describe('authentication', () => {
  it('lists the methods the server still accepts when the key is refused', async () => {
    const other = await generateKey();
    const error = await connectMock({ authorized: [other.publicKeyBlob] }).catch((e: unknown) => e);
    expect(error).toBeInstanceOf(SshError);
    expect((error as SshError).code).toBe('auth');
    expect((error as SshError).message).toContain('publickey, password');
    expect((error as SshError).message).toContain('tester');
  });

  it('sends the disconnect after a failed authentication', async () => {
    const server = new MockServer({ hostKey: await makeHostKey('ed25519'), authorized: [] });
    const p = sshConnect(server.client, { user: 'u', key: signingKeyOf(await generateKey()), verifyHostKey: async () => true });
    server.start();
    await expect(p).rejects.toMatchObject({ code: 'auth' });
    await vi.waitFor(() => expect(server.clientDisconnected).toBe('no more authentication methods available'));
  });

  it('skips the authentication banner', async () => {
    const c = await connectMock({ authBanner: 'Be nice' });
    expect(c.server.log).toContain('auth:tester:publickey');
    c.session.close();
  });

  it('authenticates with an ECDSA key', async () => {
    const real = crypto.subtle.generateKey.bind(crypto.subtle);
    vi.spyOn(crypto.subtle, 'generateKey').mockImplementation(((alg: AlgorithmIdentifier, ...rest: unknown[]) => {
      if ((alg as { name: string }).name === 'Ed25519') return Promise.reject(new Error('x'));
      return (real as (...a: unknown[]) => Promise<unknown>)(alg, ...rest);
    }) as typeof crypto.subtle.generateKey);
    const c = await connectMock();
    expect(c.clientKey.algorithm).toBe('ecdsa-sha2-nistp256');
    c.session.close();
  });
});

describe('strict kex and extensions', () => {
  it('resets sequence numbers after NEWKEYS when both sides agree', async () => {
    const c = await connectMock();
    await c.server.sendPacket(Uint8Array.of(77));
    await vi.waitFor(() => expect(c.server.log.some((l) => l.startsWith('unimplemented:'))).toBe(true));
    expect(c.server.log.find((l) => l.startsWith('unimplemented:'))).toBe('unimplemented:3');
    c.session.close();
  });

  it('keeps counting sequence numbers when the server does not offer strict kex', async () => {
    const c = await connectMock({ strict: false });
    await c.server.sendPacket(Uint8Array.of(77));
    await vi.waitFor(() => expect(c.server.log.some((l) => l.startsWith('unimplemented:'))).toBe(true));
    expect(c.server.log.find((l) => l.startsWith('unimplemented:'))).toBe('unimplemented:6');
    c.session.close();
  });

  it('refuses extra messages injected during a strict key exchange', async () => {
    const clientKey = await generateKey();
    const server = new MockServer({ hostKey: await makeHostKey('ed25519'), authorized: [clientKey.publicKeyBlob] });
    const p = sshConnect(server.client, { user: 'u', key: signingKeyOf(clientKey), verifyHostKey: async () => true });
    server.start();
    queueMicrotask(() => void server.sendPacket(Uint8Array.of(MSG.IGNORE, 0, 0, 0, 0)));
    await expect(p).rejects.toThrow('strict key exchange');
  });

  it('works without ext-info from the server', async () => {
    const c = await connectMock({ noExtInfo: true });
    c.session.close();
  });
});

describe('failure paths', () => {
  it('rejects when the server disconnects with a reason after the handshake', async () => {
    const c = await connectMock();
    const closed = new Promise<string | undefined>((r) => (c.session.onClose = r));
    await c.server.sendPacket(new Writer().u8(MSG.DISCONNECT).u32(11).string('maintenance').string('').finish());
    expect(await closed).toBe('server disconnected: maintenance');
  });

  it('fails pending execs when the server drops the connection', async () => {
    const c = await connectMock({ onExec: () => {} });
    const closed = new Promise<string | undefined>((r) => (c.session.onClose = r));
    c.server.dropConnection('reset by peer');
    expect(await closed).toBe('reset by peer');
    await expect(c.session.exec('x')).rejects.toMatchObject({ code: 'closed' });
  });

  it('rejects the connection attempt when the transport closes during the handshake', async () => {
    const raw = fakeRaw();
    const p = connectFake(raw);
    raw.onData!(utf8('SSH-2.0-x\r\n'));
    raw.onClose!('socket hang up');
    await expect(p).rejects.toThrow('socket hang up');
  });

  it('rejects an oversized packet length without waiting for the body', async () => {
    const raw = fakeRaw();
    const p = connectFake(raw);
    raw.onData!(utf8('SSH-2.0-x\r\n'));
    raw.onData!(Uint8Array.of(0x7f, 0xff, 0xff, 0xff, 1, 2, 3));
    await expect(p).rejects.toThrow('invalid packet length');
    await until(() => raw.closed);
    expect(raw.closed).toBe(true);
  });

  it('rejects a connection that is cut in the middle of a packet', async () => {
    const raw = fakeRaw();
    const p = connectFake(raw);
    raw.onData!(utf8('SSH-2.0-x\r\n'));
    raw.onData!(Uint8Array.of(0, 0, 1, 0, 8, 20));
    raw.onClose!();
    await expect(p).rejects.toThrow('connection closed');
  });

  it('rejects a server that does not start with a key exchange', async () => {
    const raw = fakeRaw();
    const p = connectFake(raw);
    raw.onData!(utf8('SSH-2.0-x\r\n'));
    const msg = new Writer().u32(12).u8(6).u8(MSG.IGNORE).u32(0).raw(new Uint8Array(6)).finish();
    raw.onData!(msg);
    await expect(p).rejects.toThrow('did not begin with a key exchange');
  });

  it('rejects SSH 1 servers and endless banners', async () => {
    const a = fakeRaw();
    const pa = connectFake(a);
    a.onData!(utf8('SSH-1.5-old\n'));
    await expect(pa).rejects.toThrow('unsupported SSH protocol version');
    const b = fakeRaw();
    const pb = connectFake(b);
    b.onData!(new Uint8Array(70000).fill(65));
    await expect(pb).rejects.toThrow('line too long');
  });

  it('writes the identification string first', async () => {
    const raw = fakeRaw();
    void connectFake(raw).catch(() => {});
    expect(new TextDecoder().decode(raw.sent[0])).toBe('SSH-2.0-overseer-web\r\n');
    raw.onClose!();
    await settle();
  });

  it('answers unknown messages with UNIMPLEMENTED carrying the sequence number', async () => {
    const c = await connectMock();
    await c.server.sendPacket(Uint8Array.of(77));
    await vi.waitFor(() => expect(c.server.log).toContain('unimplemented:3'));
    c.session.close();
  });
});

describe('session lifecycle', () => {
  it('tells the server it is leaving and reports closed', async () => {
    const c = await connectMock();
    const closed = new Promise<string | undefined>((r) => (c.session.onClose = r));
    c.session.close();
    expect(await closed).toBe('closed');
    await until(() => c.server.clientDisconnected !== null);
    expect(c.server.clientDisconnected).toBe('disconnected by user');
    c.session.close();
  });

  it('refuses global requests and answers keepalives with failure', async () => {
    const c = await connectMock();
    await c.server.sendPacket(new Writer().u8(MSG.GLOBAL_REQUEST).string('keepalive@openssh.com').bool(true).finish());
    await c.server.sendPacket(new Writer().u8(MSG.GLOBAL_REQUEST).string('hostkeys-00@openssh.com').bool(false).finish());
    await c.server.sendPacket(new Writer().u8(MSG.IGNORE).string('x').finish());
    await c.server.sendPacket(new Writer().u8(MSG.DEBUG).bool(false).string('hi').string('').finish());
    await c.server.sendPacket(new Writer().u8(MSG.CHANNEL_OPEN).string('x11').u32(5).u32(1).u32(1).finish());
    await vi.waitFor(() => expect(c.server.log.filter((l) => l === `msg:${MSG.REQUEST_FAILURE}` || l === `msg:${MSG.CHANNEL_OPEN_FAILURE}`)).toHaveLength(2));
    c.session.close();
  });

  it('sends keepalives and stays up while the server answers', async () => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval'] });
    const c = await connectMock({}, { keepAliveMs: 1000 });
    let closed = false;
    c.session.onClose = () => (closed = true);
    vi.advanceTimersByTime(1000);
    await answered(c, 1);
    vi.advanceTimersByTime(1000);
    await answered(c, 2);
    expect(c.server.log.filter((l) => l === 'global:keepalive@openssh.com')).toHaveLength(2);
    expect(closed).toBe(false);
    c.session.close();
    await until(() => vi.getTimerCount() === 0);
  });

  it('does not tick the keepalive timer while a test waits for the server', async () => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval'] });
    const c = await connectMock({}, { keepAliveMs: 1000 });
    vi.advanceTimersByTime(1000);
    await answered(c, 1);
    for (let i = 0; i < 80; i++) await settle();
    expect(c.server.log.filter((l) => l === 'global:keepalive@openssh.com')).toHaveLength(1);
    c.session.close();
  });

  it('drops the connection when a keepalive goes unanswered', async () => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval'] });
    const c = await connectMock({ silentKeepalive: true }, { keepAliveMs: 1000 });
    const closed = new Promise<string | undefined>((r) => (c.session.onClose = r));
    vi.advanceTimersByTime(1000);
    await until(() => c.server.log.includes('global:keepalive@openssh.com'));
    vi.advanceTimersByTime(1000);
    expect(await closed).toBe('keepalive timeout');
  });

  it('rekeys when the server starts a new key exchange and keeps data flowing', async () => {
    const received: number[] = [];
    const c = await connectMock({
      onExec: (_c, ch) => {
        ch.onData = (d) => void ch.send(d);
      },
    });
    const ch = await c.session.exec('cat');
    ch.onData = (d) => received.push(...d);
    await ch.write(Uint8Array.of(1, 2));
    await vi.waitFor(() => expect(received).toEqual([1, 2]));
    const before = c.server.sessionId;
    await c.server.rekey();
    await ch.write(Uint8Array.of(3, 4));
    await ch.write(Uint8Array.of(5));
    await vi.waitFor(() => expect(received).toEqual([1, 2, 3, 4, 5]));
    expect(c.server.sessionId).toBe(before);
    expect(c.fingerprints).toHaveLength(1);
    c.session.close();
  });

  it('rejects a rekey that presents a different host key', async () => {
    const c = await connectMock();
    const other = await makeHostKey('ed25519');
    const closed = new Promise<string | undefined>((r) => (c.session.onClose = r));
    (c.server.opts as { hostKey: typeof other }).hostKey = other;
    await c.server.rekey();
    expect(await closed).toContain('host key changed');
  });
});
