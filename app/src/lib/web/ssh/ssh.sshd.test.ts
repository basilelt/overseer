import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from 'vitest';
import { generateKey, publicKeyLine, signingKeyOf, type StoredKey } from './keys';
import { sshConnect } from './ssh';
import type { HostKeyInfo, RawTransport, SshChannel, SshSession } from './types';

type Loader = (name: string) => any;

const load: Loader = (name) => (globalThis as unknown as { process: { getBuiltinModule: Loader } }).process.getBuiltinModule(name);
const proc = (globalThis as unknown as { process: { env: Record<string, string | undefined> } }).process;
const SSHD = '/usr/sbin/sshd';
const enabled = proc.env.OVERSEER_TEST_SSHD === '1' && load('node:fs').existsSync(SSHD);

interface Sshd {
  port: number;
  dir: string;
  child: any;
  hostPub: string;
  stderr: () => string;
}

const running: Sshd[] = [];

async function freePort(): Promise<number> {
  const net = load('node:net');
  return new Promise((resolve) => {
    const s = net.createServer();
    s.listen(0, '127.0.0.1', () => {
      const { port } = s.address();
      s.close(() => resolve(port));
    });
  });
}

async function waitListening(port: number, child: any): Promise<void> {
  const net = load('node:net');
  for (let i = 0; i < 100; i++) {
    if (child.exitCode !== null) throw new Error('sshd exited early');
    const ok = await new Promise<boolean>((res) => {
      const s = net.connect(port, '127.0.0.1');
      s.once('connect', () => (s.destroy(), res(true)));
      s.once('error', () => res(false));
    });
    if (ok) return;
    await new Promise((r) => setTimeout(r, 50));
  }
  throw new Error('sshd did not start listening');
}

async function startSshd(hostType: 'ed25519' | 'ecdsa' | 'rsa', authorized: StoredKey[]): Promise<Sshd> {
  const fs = load('node:fs');
  const os = load('node:os');
  const path = load('node:path');
  const cp = load('node:child_process');
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'overseer-sshd-'));
  const hostKey = path.join(dir, `host_${hostType}`);
  cp.execFileSync('ssh-keygen', ['-q', '-t', hostType, '-N', '', '-f', hostKey]);
  fs.writeFileSync(path.join(dir, 'authorized_keys'), authorized.map((k) => `${publicKeyLine(k, 'test')}\n`).join(''));
  const port = await freePort();
  const conf = path.join(dir, 'sshd_config');
  fs.writeFileSync(
    conf,
    [
      `Port ${port}`,
      'ListenAddress 127.0.0.1',
      `HostKey ${hostKey}`,
      `AuthorizedKeysFile ${path.join(dir, 'authorized_keys')}`,
      `PidFile ${path.join(dir, 'sshd.pid')}`,
      'UsePAM no',
      'StrictModes no',
      'PasswordAuthentication no',
      'KbdInteractiveAuthentication no',
      'PubkeyAuthentication yes',
      'RekeyLimit 256K',
      'LogLevel ERROR',
      '',
    ].join('\n'),
  );
  const child = cp.spawn(SSHD, ['-D', '-e', '-f', conf], { stdio: ['ignore', 'ignore', 'pipe'] });
  let err = '';
  child.stderr.on('data', (d: { toString(): string }) => (err += d.toString()));
  const sshd: Sshd = { port, dir, child, hostPub: fs.readFileSync(`${hostKey}.pub`, 'utf8'), stderr: () => err };
  running.push(sshd);
  await waitListening(port, child);
  return sshd;
}

function stopSshd(s: Sshd): void {
  const fs = load('node:fs');
  if (s.child.exitCode === null) s.child.kill('SIGKILL');
  fs.rmSync(s.dir, { recursive: true, force: true });
}

function socketTransport(port: number): RawTransport {
  const net = load('node:net');
  const sock = net.connect(port, '127.0.0.1');
  sock.setNoDelay(true);
  const t: RawTransport = {
    write: (d) => void sock.write(d),
    onData: null,
    onClose: null,
    close: () => sock.destroy(),
  };
  sock.on('data', (d: Uint8Array) => t.onData?.(new Uint8Array(d.buffer, d.byteOffset, d.length)));
  sock.on('close', () => t.onClose?.());
  sock.on('error', (e: Error) => t.onClose?.(e.message));
  return t;
}

const user = enabled ? load('node:os').userInfo().username : '';

async function connect(sshd: Sshd, key: StoredKey, verify: (i: HostKeyInfo) => boolean = () => true): Promise<SshSession> {
  return sshConnect(socketTransport(sshd.port), { user, key: signingKeyOf(key), verifyHostKey: async (i) => verify(i) });
}

function collect(ch: SshChannel) {
  const out = { data: [] as number[], err: [] as number[], closed: false, status: undefined as number | undefined };
  ch.onData = (d) => {
    for (const b of d) out.data.push(b);
  };
  ch.onStderr = (d) => {
    for (const b of d) out.err.push(b);
  };
  ch.onClose = (s) => {
    out.closed = true;
    out.status = s;
  };
  return out;
}

const text = (b: number[]) => new TextDecoder().decode(Uint8Array.from(b));

describe.skipIf(!enabled)('against a real OpenSSH sshd', () => {
  let key: StoredKey;
  let main: Sshd;
  const sessions: SshSession[] = [];

  beforeAll(async () => {
    key = await generateKey();
    main = await startSshd('ed25519', [key]);
  }, 30000);

  afterEach(() => {
    for (const s of sessions.splice(0)) s.close();
    vi.restoreAllMocks();
  });

  afterAll(() => {
    for (const s of running.splice(0)) stopSshd(s);
  });

  async function session(sshd = main, k = key, verify?: (i: HostKeyInfo) => boolean): Promise<SshSession> {
    const s = await connect(sshd, k, verify);
    sessions.push(s);
    return s;
  }

  it('shows the host key fingerprint that ssh-keygen reports', async () => {
    const seen: HostKeyInfo[] = [];
    await session(main, key, (i) => (seen.push(i), true));
    const expected = load('node:child_process').execFileSync('ssh-keygen', ['-lf', `${main.dir}/host_ed25519.pub`]).toString();
    expect(seen[0].algorithm).toBe('ssh-ed25519');
    expect(expected).toContain(seen[0].fingerprint);
  });

  it('runs a command, streaming stdout both ways and ending with exit status 0', async () => {
    const s = await session();
    const ch = await s.exec('echo hello; cat');
    const out = collect(ch);
    await ch.write(new TextEncoder().encode('world\n'));
    ch.sendEof();
    await vi.waitFor(() => expect(out.closed).toBe(true), { timeout: 10000 });
    expect(text(out.data)).toBe('hello\nworld\n');
    expect(out.status).toBe(0);
  });

  it('separates stderr and reports the exit status', async () => {
    const s = await session();
    const ch = await s.exec('echo out; echo err >&2; exit 7');
    const out = collect(ch);
    await vi.waitFor(() => expect(out.closed).toBe(true), { timeout: 10000 });
    expect(text(out.data)).toBe('out\n');
    expect(text(out.err)).toBe('err\n');
    expect(out.status).toBe(7);
  });

  it('moves 5 MiB through cat in both directions across server-initiated rekeys', async () => {
    const s = await session();
    const total = 5 * 1024 * 1024;
    const payload = new Uint8Array(total).map((_, i) => (i * 31 + 7) & 0xff);
    const ch = await s.exec('cat');
    let received = 0;
    let sum = 0;
    ch.onData = (d) => {
      received += d.length;
      for (let i = 0; i < d.length; i++) sum = (sum + d[i]) >>> 0;
    };
    const closed = new Promise<void>((r) => (ch.onClose = () => r()));
    await ch.write(payload);
    ch.sendEof();
    await closed;
    let expected = 0;
    for (const b of payload) expected = (expected + b) >>> 0;
    expect(received).toBe(total);
    expect(sum).toBe(expected);
  }, 60000);

  it('runs a second command on the same connection after the first ended', async () => {
    const s = await session();
    for (const word of ['one', 'two']) {
      const ch = await s.exec(`echo ${word}`);
      const out = collect(ch);
      await vi.waitFor(() => expect(out.closed).toBe(true), { timeout: 10000 });
      expect(text(out.data)).toBe(`${word}\n`);
    }
  });

  it('refuses a key the server does not know and lists the accepted methods', async () => {
    const stranger = await generateKey();
    const error = await connect(main, stranger).catch((e: unknown) => e);
    expect((error as Error).message).toContain('publickey');
    expect((error as { code: string }).code).toBe('auth');
  });

  it('refuses the connection when the host key is rejected', async () => {
    await expect(connect(main, key, () => false)).rejects.toMatchObject({ code: 'host-key' });
  });

  it('authenticates with an ECDSA key', async () => {
    const real = crypto.subtle.generateKey.bind(crypto.subtle);
    vi.spyOn(crypto.subtle, 'generateKey').mockImplementation(((alg: AlgorithmIdentifier, ...rest: unknown[]) => {
      if ((alg as { name: string }).name === 'Ed25519') return Promise.reject(new Error('x'));
      return (real as (...a: unknown[]) => Promise<unknown>)(alg, ...rest);
    }) as typeof crypto.subtle.generateKey);
    const ec = await generateKey();
    vi.restoreAllMocks();
    expect(ec.algorithm).toBe('ecdsa-sha2-nistp256');
    const sshd = await startSshd('ed25519', [ec]);
    const s = await session(sshd, ec);
    const ch = await s.exec('echo ec');
    const out = collect(ch);
    await vi.waitFor(() => expect(out.closed).toBe(true), { timeout: 10000 });
    expect(text(out.data)).toBe('ec\n');
  }, 30000);

  it.each(['ecdsa', 'rsa'] as const)('verifies a %s host key', async (type) => {
    const sshd = await startSshd(type, [key]);
    const seen: HostKeyInfo[] = [];
    const s = await session(sshd, key, (i) => (seen.push(i), true));
    expect(seen[0].algorithm).toBe(type === 'ecdsa' ? 'ecdsa-sha2-nistp256' : 'rsa-sha2-512');
    const ch = await s.exec('echo ok');
    const out = collect(ch);
    await vi.waitFor(() => expect(out.closed).toBe(true), { timeout: 10000 });
    expect(text(out.data)).toBe('ok\n');
  }, 30000);

  it('reports the close of the session when the connection drops', async () => {
    const t = socketTransport(main.port);
    const s = await sshConnect(t, { user, key: signingKeyOf(key), verifyHostKey: async () => true });
    sessions.push(s);
    const closed = new Promise<string | undefined>((r) => (s.onClose = r));
    const ch = await s.exec('sleep 30');
    const out = collect(ch);
    t.close();
    expect(await closed).toBe('connection closed');
    expect(out.closed).toBe(true);
    await expect(s.exec('echo')).rejects.toMatchObject({ code: 'closed' });
  }, 30000);
});
