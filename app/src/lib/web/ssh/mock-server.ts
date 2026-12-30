import { bs, ecdsaSshFromRaw, subtle, verifySignature, wrapSignature } from './hostkey';
import { CIPHER, EXT_INFO_CLIENT, KEX_ALGORITHM, MSG, STRICT_CLIENT, STRICT_SERVER, deriveKeys, exchangeHash, newEphemeral, parseKexInit, sharedSecret } from './kex';
import { ByteQueue, Receiver, Sender, gcmState } from './packet';
import type { RawTransport } from './types';
import { Reader, Writer, fromUtf8, toBase64, utf8 } from './wire';

export interface MockHostKey {
  algorithm: string;
  blob: Uint8Array;
  sign(data: Uint8Array): Promise<Uint8Array>;
}

export type HostKind = 'ed25519' | 'ecdsa' | 'rsa-sha2-512' | 'rsa-sha2-256';

function bigEndian(b64url: string): Uint8Array {
  const s = b64url.replace(/-/g, '+').replace(/_/g, '/');
  const bin = atob(s + '='.repeat((4 - (s.length % 4)) % 4));
  return Uint8Array.from(bin, (c) => c.charCodeAt(0));
}

export async function makeHostKey(kind: HostKind): Promise<MockHostKey> {
  const s = subtle();
  if (kind === 'ed25519') {
    const pair = (await s.generateKey('Ed25519', true, ['sign', 'verify'])) as CryptoKeyPair;
    const raw = new Uint8Array(await s.exportKey('raw', pair.publicKey));
    return {
      algorithm: 'ssh-ed25519',
      blob: new Writer().string('ssh-ed25519').string(raw).finish(),
      sign: async (d) => new Uint8Array(await s.sign('Ed25519', pair.privateKey, bs(d))),
    };
  }
  if (kind === 'ecdsa') {
    const pair = (await s.generateKey({ name: 'ECDSA', namedCurve: 'P-256' }, true, ['sign', 'verify'])) as CryptoKeyPair;
    const raw = new Uint8Array(await s.exportKey('raw', pair.publicKey));
    return {
      algorithm: 'ecdsa-sha2-nistp256',
      blob: new Writer().string('ecdsa-sha2-nistp256').string('nistp256').string(raw).finish(),
      sign: async (d) => ecdsaSshFromRaw(new Uint8Array(await s.sign({ name: 'ECDSA', hash: 'SHA-256' }, pair.privateKey, bs(d)))),
    };
  }
  const hash = kind === 'rsa-sha2-512' ? 'SHA-512' : 'SHA-256';
  const pair = (await s.generateKey({ name: 'RSASSA-PKCS1-v1_5', modulusLength: 2048, publicExponent: Uint8Array.of(1, 0, 1), hash }, true, ['sign', 'verify'])) as CryptoKeyPair;
  const jwk = await s.exportKey('jwk', pair.publicKey);
  return {
    algorithm: kind,
    blob: new Writer().string('ssh-rsa').mpint(bigEndian(jwk.e!)).mpint(bigEndian(jwk.n!)).finish(),
    sign: async (d) => new Uint8Array(await s.sign('RSASSA-PKCS1-v1_5', pair.privateKey, bs(d))),
  };
}

export class MockChannel {
  clientId = 0;
  window = 0;
  maxPacket = 0;
  onData: ((d: Uint8Array) => void) | null = null;
  onEof: (() => void) | null = null;
  onClose: (() => void) | null = null;
  received = 0;
  biggest = 0;
  private waiters: (() => void)[] = [];

  constructor(
    readonly id: number,
    private readonly server: MockServer,
  ) {}

  wake(): void {
    for (const w of this.waiters.splice(0)) w();
  }

  async send(data: Uint8Array, stderr = false): Promise<void> {
    let off = 0;
    while (off < data.length) {
      const n = this.server.opts.ignoreWindow ? Math.min(data.length - off, this.maxPacket) : Math.min(data.length - off, this.window, this.maxPacket);
      if (n === 0) {
        await new Promise<void>((r) => this.waiters.push(r));
        continue;
      }
      this.window -= n;
      const w = new Writer(n + 16).u8(stderr ? MSG.CHANNEL_EXTENDED_DATA : MSG.CHANNEL_DATA).u32(this.clientId);
      if (stderr) w.u32(1);
      await this.server.sendPacket(w.string(data.subarray(off, off + n)).finish());
      off += n;
    }
  }

  grant(n: number): Promise<void> {
    return this.server.sendPacket(new Writer().u8(MSG.CHANNEL_WINDOW_ADJUST).u32(this.clientId).u32(n).finish());
  }

  eof(): Promise<void> {
    return this.server.sendPacket(new Writer().u8(MSG.CHANNEL_EOF).u32(this.clientId).finish());
  }

  exit(status: number): Promise<void> {
    return this.server.sendPacket(new Writer().u8(MSG.CHANNEL_REQUEST).u32(this.clientId).string('exit-status').bool(false).u32(status).finish());
  }

  close(): Promise<void> {
    return this.server.sendPacket(new Writer().u8(MSG.CHANNEL_CLOSE).u32(this.clientId).finish());
  }
}

export interface MockOptions {
  hostKey: MockHostKey;
  authorized?: Uint8Array[];
  strict?: boolean;
  banner?: string;
  window?: number;
  maxPacket?: number;
  noExtInfo?: boolean;
  onExec?(command: string, channel: MockChannel): void;
  manualWindow?: boolean;
  ignoreWindow?: boolean;
  refuseOpen?: boolean;
  refuseExec?: boolean;
  silentKeepalive?: boolean;
  authBanner?: string;
  kexOverride?: { kex?: string[]; cipher?: string[] };
}

const SERVER_ID = 'SSH-2.0-mock';

export class MockServer {
  readonly client: RawTransport;
  readonly log: string[] = [];
  private readonly watchers = new Set<() => void>();
  readonly channels = new Map<number, MockChannel>();
  sessionId: Uint8Array | null = null;
  clientDisconnected: string | null = null;
  private onClientData: ((d: Uint8Array) => void) | null = null;
  private clientOnData: ((d: Uint8Array) => void) | null = null;
  private clientOnClose: ((r?: string) => void) | null = null;
  private readonly queue = new ByteQueue();
  private readonly sender = new Sender();
  private readonly receiver = new Receiver();
  private chain: Promise<void> = Promise.resolve();
  private idSeen = false;
  private clientId = '';
  private clientInit: Uint8Array | null = null;
  private serverInit: Uint8Array | null = null;
  private strict = false;
  private keys: Awaited<ReturnType<typeof deriveKeys>> | null = null;
  private pumping = false;
  private nextChannel = 0;
  closed = false;

  constructor(readonly opts: MockOptions) {
    const self = this;
    this.client = {
      onData: null,
      onClose: null,
      write(d) {
        const copy = d.slice();
        queueMicrotask(() => self.receive(copy));
      },
      close() {
        self.closed = true;
      },
    };
    Object.defineProperty(this.client, 'onData', { get: () => this.clientOnData, set: (v) => (this.clientOnData = v) });
    Object.defineProperty(this.client, 'onClose', { get: () => this.clientOnClose, set: (v) => (this.clientOnClose = v) });
  }

  private note(entry: string): void {
    this.log.push(entry);
    for (const w of [...this.watchers]) w();
  }

  logged(test: (log: string[]) => boolean): Promise<void> {
    return new Promise((resolve) => {
      const check = () => {
        if (!test(this.log)) return;
        this.watchers.delete(check);
        resolve();
      };
      this.watchers.add(check);
      check();
    });
  }

  start(): void {
    queueMicrotask(() => {
      if (this.opts.banner) this.sendRaw(utf8(this.opts.banner));
      this.sendRaw(utf8(`${SERVER_ID}\r\n`));
      this.serverInit = this.buildInit();
      void this.sendPacket(this.serverInit);
    });
  }

  rekey(): Promise<void> {
    this.kexGate = new Promise((res) => (this.openKex = res));
    this.serverInit = this.buildInit();
    return this.sendPacket(this.serverInit);
  }

  sendRaw(d: Uint8Array): void {
    queueMicrotask(() => this.clientOnData?.(d));
  }

  dropConnection(reason?: string): void {
    queueMicrotask(() => this.clientOnClose?.(reason));
  }

  async sendPacket(payload: Uint8Array): Promise<void> {
    while (this.kexGate && ![MSG.DISCONNECT, MSG.KEXINIT, MSG.NEWKEYS, MSG.KEX_ECDH_REPLY].includes(payload[0] as 1)) await this.kexGate;
    const p = this.chain.then(async () => {
      this.sendRaw(await this.sender.encode(payload));
    });
    this.chain = p.catch(() => {});
    return p;
  }

  private kexGate: Promise<void> | null = null;
  private openKex: (() => void) | null = null;

  private buildInit(): Uint8Array {
    const o = this.opts;
    const kex = o.kexOverride?.kex ?? [KEX_ALGORITHM, ...(o.strict === false ? [] : [STRICT_SERVER])];
    const cipher = o.kexOverride?.cipher ?? [CIPHER];
    const w = new Writer(512).u8(MSG.KEXINIT).raw(crypto.getRandomValues(new Uint8Array(16)));
    w.nameList(kex).nameList([o.hostKey.algorithm]).nameList(cipher).nameList(cipher);
    w.nameList(['hmac-sha2-256']).nameList(['hmac-sha2-256']).nameList(['none']).nameList(['none']);
    w.nameList([]).nameList([]).bool(false).u32(0);
    return w.finish();
  }

  private receive(d: Uint8Array): void {
    this.queue.push(d);
    void this.pump();
  }

  private async pump(): Promise<void> {
    if (this.pumping) return;
    this.pumping = true;
    try {
      for (;;) {
        if (!this.idSeen) {
          const line = this.queue.takeLine(1 << 16);
          if (!line) break;
          this.clientId = fromUtf8(line).replace(/\r?\n$/, '');
          this.idSeen = true;
          continue;
        }
        const pkt = await this.receiver.next(this.queue);
        if (!pkt) break;
        await this.handle(pkt.payload);
      }
    } finally {
      this.pumping = false;
    }
  }

  private async handle(p: Uint8Array): Promise<void> {
    const r = new Reader(p.subarray(1));
    switch (p[0]) {
      case MSG.DISCONNECT: {
        r.u32();
        this.clientDisconnected = r.text();
        return;
      }
      case MSG.KEXINIT: {
        this.clientInit = p.slice();
        const info = parseKexInit(p);
        this.strict = info.kex.includes(STRICT_CLIENT) && this.opts.strict !== false;
        return;
      }
      case MSG.KEX_ECDH_INIT:
        return this.ecdh(r.string().slice());
      case MSG.NEWKEYS: {
        const k = this.keys!;
        this.receiver.install(await gcmState(k.keyC2S, k.ivC2S), this.strict);
        if (!this.opts.noExtInfo && this.clientInit && parseKexInit(this.clientInit).kex.includes(EXT_INFO_CLIENT)) {
          await this.sendPacket(new Writer().u8(MSG.EXT_INFO).u32(1).string('server-sig-algs').string('ssh-ed25519,ecdsa-sha2-nistp256').finish());
        }
        return;
      }
      case MSG.SERVICE_REQUEST:
        this.note(`service:${r.text()}`);
        return void (await this.sendPacket(new Writer().u8(MSG.SERVICE_ACCEPT).string('ssh-userauth').finish()));
      case MSG.USERAUTH_REQUEST:
        return this.auth(p);
      case MSG.CHANNEL_OPEN:
        return this.open(r);
      case MSG.CHANNEL_REQUEST:
        return this.request(r);
      case MSG.CHANNEL_DATA: {
        const ch = this.channels.get(r.u32())!;
        const data = r.string();
        ch.received += data.length;
        ch.biggest = Math.max(ch.biggest, data.length);
        ch.onData?.(data.slice());
        if (this.opts.manualWindow) return;
        const grant = new Writer().u8(MSG.CHANNEL_WINDOW_ADJUST).u32(ch.clientId).u32(data.length).finish();
        void this.sendPacket(grant);
        return;
      }
      case MSG.CHANNEL_WINDOW_ADJUST: {
        const ch = this.channels.get(r.u32())!;
        ch.window += r.u32();
        ch.wake();
        return;
      }
      case MSG.CHANNEL_EOF:
        this.channels.get(r.u32())?.onEof?.();
        return;
      case MSG.CHANNEL_CLOSE: {
        const ch = this.channels.get(r.u32());
        if (ch) {
          ch.onClose?.();
          await ch.close();
        }
        return;
      }
      case MSG.UNIMPLEMENTED:
        this.note(`unimplemented:${r.u32()}`);
        return;
      case MSG.GLOBAL_REQUEST:
        this.note(`global:${r.text()}`);
        if (r.bool() && !this.opts.silentKeepalive) {
          await this.sendPacket(Uint8Array.of(MSG.REQUEST_FAILURE));
          this.note('answered');
        }
        return;
      default:
        this.note(`msg:${p[0]}`);
    }
  }

  private async ecdh(qc: Uint8Array): Promise<void> {
    const eph = await newEphemeral();
    const secret = await sharedSecret(eph.privateKey, qc);
    const hash = await exchangeHash({
      clientId: this.clientId,
      serverId: SERVER_ID,
      clientKexInit: this.clientInit!,
      serverKexInit: this.serverInit!,
      hostKeyBlob: this.opts.hostKey.blob,
      clientPublic: qc,
      serverPublic: eph.publicRaw,
      secret,
    });
    this.sessionId ??= hash;
    const sig = wrapSignature(this.opts.hostKey.algorithm, await this.opts.hostKey.sign(hash));
    this.keys = await deriveKeys(secret, hash, this.sessionId);
    await this.sendPacket(new Writer().u8(MSG.KEX_ECDH_REPLY).string(this.opts.hostKey.blob).string(eph.publicRaw).string(sig).finish());
    const send = await gcmState(this.keys.keyS2C, this.keys.ivS2C);
    this.chain = this.chain.then(async () => {
      this.sendRaw(await this.sender.encode(Uint8Array.of(MSG.NEWKEYS)));
      this.sender.install(send, this.strict);
      this.kexGate = null;
      this.openKex?.();
    });
  }

  private async auth(p: Uint8Array): Promise<void> {
    const r = new Reader(p.subarray(1));
    const user = r.text();
    r.string();
    const method = r.text();
    this.note(`auth:${user}:${method}`);
    if (method !== 'publickey') return void (await this.sendPacket(new Writer().u8(MSG.USERAUTH_FAILURE).nameList(['publickey']).bool(false).finish()));
    r.bool();
    const alg = r.text();
    const blob = r.string().slice();
    const sig = r.string().slice();
    const signed = new Writer()
      .string(this.sessionId!)
      .u8(MSG.USERAUTH_REQUEST)
      .string(user)
      .string('ssh-connection')
      .string('publickey')
      .bool(true)
      .string(alg)
      .string(blob)
      .finish();
    let ok = false;
    try {
      ok = (this.opts.authorized ?? []).some((a) => toBase64(a) === toBase64(blob)) && (await verifySignature(alg, blob, sig, signed));
    } catch {
      ok = false;
    }
    if (!ok) return void (await this.sendPacket(new Writer().u8(MSG.USERAUTH_FAILURE).nameList(['publickey', 'password']).bool(false).finish()));
    if (this.opts.authBanner) await this.sendPacket(new Writer().u8(MSG.USERAUTH_BANNER).string(this.opts.authBanner).string('').finish());
    await this.sendPacket(Uint8Array.of(MSG.USERAUTH_SUCCESS));
  }

  private async open(r: Reader): Promise<void> {
    r.text();
    const clientId = r.u32();
    if (this.opts.refuseOpen) {
      return void (await this.sendPacket(new Writer().u8(MSG.CHANNEL_OPEN_FAILURE).u32(clientId).u32(2).string('no sessions today').string('').finish()));
    }
    const ch = new MockChannel(this.nextChannel++, this);
    ch.clientId = clientId;
    ch.window = r.u32();
    ch.maxPacket = Math.min(r.u32(), this.opts.maxPacket ?? 32768);
    this.channels.set(ch.id, ch);
    await this.sendPacket(new Writer().u8(MSG.CHANNEL_OPEN_CONFIRMATION).u32(clientId).u32(ch.id).u32(this.opts.window ?? 2097152).u32(this.opts.maxPacket ?? 32768).finish());
  }

  private async request(r: Reader): Promise<void> {
    const ch = this.channels.get(r.u32())!;
    const name = r.text();
    const want = r.bool();
    if (name !== 'exec') {
      if (want) await this.sendPacket(new Writer().u8(MSG.CHANNEL_FAILURE).u32(ch.clientId).finish());
      return;
    }
    const command = r.text();
    this.note(`exec:${command}`);
    if (this.opts.refuseExec) return void (await this.sendPacket(new Writer().u8(MSG.CHANNEL_FAILURE).u32(ch.clientId).finish()));
    if (want) await this.sendPacket(new Writer().u8(MSG.CHANNEL_SUCCESS).u32(ch.clientId).finish());
    this.opts.onExec?.(command, ch);
  }
}

export interface Connected {
  server: MockServer;
  session: import('./types').SshSession;
  clientKey: import('./keys').StoredKey;
  fingerprints: string[];
}

export async function connectMock(
  opts: Partial<MockOptions> = {},
  client: { verify?: (i: import('./types').HostKeyInfo) => boolean; keepAliveMs?: number; user?: string } = {},
): Promise<Connected> {
  const { generateKey, signingKeyOf } = await import('./keys');
  const { sshConnect } = await import('./ssh');
  const clientKey = await generateKey();
  const hostKey = opts.hostKey ?? (await makeHostKey('ed25519'));
  const server = new MockServer({ authorized: [clientKey.publicKeyBlob], ...opts, hostKey });
  const fingerprints: string[] = [];
  const pending = sshConnect(server.client, {
    user: client.user ?? 'tester',
    key: signingKeyOf(clientKey),
    keepAliveMs: client.keepAliveMs,
    verifyHostKey: async (info) => {
      fingerprints.push(info.fingerprint);
      return client.verify ? client.verify(info) : true;
    },
  });
  server.start();
  const session = await pending;
  return { server, session, clientKey, fingerprints };
}

export function echoExec(command: string, ch: MockChannel): void {
  void command;
  ch.onData = (d) => void ch.send(d);
  ch.onEof = () => {
    void ch.exit(0).then(() => ch.eof()).then(() => ch.close());
  };
}
