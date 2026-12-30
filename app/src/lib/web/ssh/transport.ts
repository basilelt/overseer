import { SshError } from './errors';
import { HostKeyError, hostKeyInfo, verifySignature } from './hostkey';
import {
  MSG,
  type KexInit,
  type Negotiated,
  buildKexInit,
  deriveKeys,
  exchangeHash,
  negotiate,
  newEphemeral,
  parseKexInit,
  sharedSecret,
  type Ephemeral,
} from './kex';
import { ByteQueue, Receiver, Sender, gcmState, type GcmState } from './packet';
import type { HostKeyInfo, RawTransport } from './types';
import { Reader, WireError, Writer, equalBytes, fromUtf8, utf8 } from './wire';

export const CLIENT_ID = 'SSH-2.0-overseer-web';
const MAX_PREAMBLE = 65536;
const MAX_ID_LINE = 255;
/** Reading waits while the user looks at the host key, and an honest server has little to send by then. */
export const MAX_EARLY_BYTES = 512 * 1024;

interface PendingKeys {
  send: GcmState;
  recv: GcmState;
}

export type MessageHandler = (payload: Uint8Array, seq: number) => void | Promise<void>;

export class Transport {
  onMessage: MessageHandler | null = null;
  onClose: ((reason: string) => void) | null = null;
  sessionId: Uint8Array | null = null;
  serverSigAlgs: string[] = [];
  serverId = '';

  private readonly queue = new ByteQueue();
  private readonly sender = new Sender();
  private readonly receiver = new Receiver();
  private chain: Promise<void> = Promise.resolve();
  private gate: Promise<void> | null = null;
  private openGate: (() => void) | null = null;
  private idSeen = false;
  private pumping = false;
  private arrived = false;
  private closed = false;
  private strict = false;
  private firstKexDone = false;
  private skipPacket = false;
  private sawServerKexInit = false;
  private ourKexInit: Uint8Array | null = null;
  private serverKexInit: Uint8Array | null = null;
  private negotiated: Negotiated | null = null;
  private ephemeral: Ephemeral | null = null;
  private keys: PendingKeys | null = null;
  private hostKeyBlob: Uint8Array | null = null;
  private waiter: { res: (p: Uint8Array) => void; rej: (e: Error) => void } | null = null;
  private readyResolve!: () => void;
  private readyReject!: (e: Error) => void;
  private readonly ready = new Promise<void>((res, rej) => {
    this.readyResolve = res;
    this.readyReject = rej;
  });

  constructor(
    private readonly raw: RawTransport,
    private readonly verifyHostKey: (info: HostKeyInfo) => Promise<boolean>,
  ) {
    this.ready.catch(() => {});
  }

  start(): Promise<void> {
    this.raw.onData = (d) => {
      if (this.closed) return;
      this.queue.push(d);
      if (!this.firstKexDone && this.queue.length > MAX_EARLY_BYTES) return this.fail(new SshError('protocol', 'too much data before the key exchange ended'));
      this.arrived = true;
      void this.pump();
    };
    this.raw.onClose = (reason) => this.shutdown(reason ?? 'connection closed');
    this.raw.write(utf8(`${CLIENT_ID}\r\n`));
    this.beginKex();
    return this.ready;
  }

  get isClosed(): boolean {
    return this.closed;
  }

  async send(payload: Uint8Array): Promise<void> {
    while (this.gate && !this.closed) await this.gate;
    return this.enqueue(payload);
  }

  next(): Promise<Uint8Array> {
    if (this.closed) return Promise.reject(new SshError('closed', 'connection closed'));
    return new Promise((res, rej) => {
      this.waiter = { res, rej };
    });
  }

  cancelNext(): void {
    this.waiter = null;
  }

  disconnect(code: number, text: string, reason = text): void {
    this.shutdown(reason, { code, text });
  }

  close(): void {
    this.disconnect(11, 'disconnected by user', 'closed');
  }

  private enqueue(payload: Uint8Array): Promise<void> {
    if (this.closed) return Promise.reject(new SshError('closed', 'connection closed'));
    return this.chain_(() => this.writePacket(payload));
  }

  private chain_(step: () => Promise<void>): Promise<void> {
    const p = this.chain.then(step);
    this.chain = p.catch(() => {});
    return p;
  }

  private async writePacket(payload: Uint8Array): Promise<void> {
    this.raw.write(await this.sender.encode(payload));
  }

  private shutdown(reason: string, disc?: { code: number; text: string }): void {
    if (this.closed) return;
    this.closed = true;
    this.openGate?.();
    this.waiter?.rej(new SshError('closed', reason));
    this.waiter = null;
    const finish = () => {
      this.raw.onData = null;
      this.raw.onClose = null;
      this.raw.close();
      this.readyReject(new SshError(this.firstKexDone ? 'closed' : 'protocol', reason));
      this.onClose?.(reason);
    };
    if (!disc) return finish();
    const w = new Writer().u8(MSG.DISCONNECT).u32(disc.code).string(disc.text).string('');
    void this.chain_(() => this.writePacket(w.finish())).then(finish, finish);
  }

  private fail(e: unknown): void {
    const err = e instanceof WireError ? new SshError('protocol', e.message) : e instanceof Error ? e : new Error(String(e));
    this.readyReject(err);
    this.shutdown(err.message, { code: (err instanceof SshError && err.code === 'host-key') || (err as { code?: string }).code === 'hostKeyChanged' ? 9 : 2, text: err.message });
  }

  private async pump(): Promise<void> {
    if (this.pumping) return;
    this.pumping = true;
    try {
      while (!this.closed) {
        this.arrived = false;
        if (!this.idSeen) {
          if (!this.readIdentification()) {
            if (this.arrived) continue;
            break;
          }
          continue;
        }
        const pkt = await this.receiver.next(this.queue);
        if (!pkt) {
          if (this.arrived) continue;
          break;
        }
        if (this.skipPacket) {
          this.skipPacket = false;
          continue;
        }
        await this.dispatch(pkt.payload, pkt.seq);
      }
    } catch (e) {
      this.fail(e);
    } finally {
      this.pumping = false;
    }
  }

  private readIdentification(): boolean {
    for (;;) {
      const line = this.queue.takeLine(MAX_PREAMBLE);
      if (!line) return false;
      let end = line.length - 1;
      if (end > 0 && line[end - 1] === 13) end--;
      const text = fromUtf8(line.subarray(0, end));
      if (!text.startsWith('SSH-')) continue;
      if (text.length > MAX_ID_LINE) throw new SshError('protocol', 'server identification too long');
      if (!text.startsWith('SSH-2.0-') && !text.startsWith('SSH-1.99-')) {
        throw new SshError('unsupported', `unsupported SSH protocol version: ${text}`);
      }
      this.serverId = text;
      this.idSeen = true;
      return true;
    }
  }

  private beginKex(): void {
    this.gate ??= new Promise<void>((res) => {
      this.openGate = res;
    });
    const init = buildKexInit(!this.firstKexDone);
    this.ourKexInit = init;
    this.serverKexInit = null;
    this.negotiated = null;
    this.ephemeral = null;
    this.keys = null;
    void this.chain_(() => this.writePacket(init)).catch(() => {});
  }

  private endKex(): void {
    this.ourKexInit = null;
    this.serverKexInit = null;
    this.openGate?.();
    this.gate = null;
    this.openGate = null;
  }

  private async dispatch(payload: Uint8Array, seq: number): Promise<void> {
    const type = payload[0];
    if (!this.sawServerKexInit && type !== MSG.KEXINIT && type !== MSG.DISCONNECT) {
      throw new SshError('protocol', 'server did not begin with a key exchange');
    }
    if (this.strict && !this.firstKexDone && !(type === MSG.KEXINIT || type === MSG.NEWKEYS || type === MSG.KEX_ECDH_REPLY || type === MSG.DISCONNECT)) {
      throw new SshError('protocol', 'unexpected message during the strict key exchange');
    }
    switch (type) {
      case MSG.DISCONNECT: {
        const r = new Reader(payload.subarray(1));
        r.u32();
        const text = r.text();
        this.shutdown(`server disconnected${text ? `: ${text}` : ''}`);
        return;
      }
      case MSG.IGNORE:
      case MSG.DEBUG:
        return;
      case MSG.UNIMPLEMENTED:
        return;
      case MSG.EXT_INFO:
        this.parseExtInfo(payload);
        return;
      case MSG.KEXINIT:
        return this.onKexInit(payload);
      case MSG.KEX_ECDH_REPLY:
        return this.onEcdhReply(payload);
      case MSG.NEWKEYS:
        return this.onNewKeys();
      default:
        if (this.ourKexInit && this.serverKexInit) {
          throw new SshError('protocol', `unexpected message ${type} during the key exchange`);
        }
        if (this.waiter) {
          const w = this.waiter;
          this.waiter = null;
          w.res(payload);
          return;
        }
        if (this.onMessage) return this.onMessage(payload, seq);
        void this.send(new Writer().u8(MSG.UNIMPLEMENTED).u32(seq).finish()).catch(() => {});
    }
  }

  private parseExtInfo(payload: Uint8Array): void {
    const r = new Reader(payload.subarray(1));
    const n = r.u32();
    for (let i = 0; i < n; i++) {
      const name = r.text();
      const value = r.text();
      if (name === 'server-sig-algs') this.serverSigAlgs = value.split(',');
    }
  }

  private async onKexInit(payload: Uint8Array): Promise<void> {
    if (this.serverKexInit) throw new SshError('protocol', 'repeated KEXINIT');
    this.sawServerKexInit = true;
    if (!this.ourKexInit) this.beginKex();
    const info: KexInit = parseKexInit(payload);
    const neg = negotiate(info);
    if (!this.firstKexDone) this.strict = neg.strict;
    this.negotiated = neg;
    this.serverKexInit = payload.slice();
    this.skipPacket = neg.skipGuess;
    this.ephemeral = await newEphemeral();
    const init = new Writer().u8(MSG.KEX_ECDH_INIT).string(this.ephemeral.publicRaw).finish();
    void this.chain_(() => this.writePacket(init)).catch(() => {});
  }

  private async onEcdhReply(payload: Uint8Array): Promise<void> {
    const neg = this.negotiated;
    const eph = this.ephemeral;
    if (!neg || !eph || !this.ourKexInit || !this.serverKexInit) throw new SshError('protocol', 'unexpected KEX_ECDH_REPLY');
    const r = new Reader(payload.subarray(1));
    const blob = r.string().slice();
    const serverPublic = r.string().slice();
    const signature = r.string().slice();
    this.ephemeral = null;
    const secret = await sharedSecret(eph.privateKey, serverPublic);
    const hash = await exchangeHash({
      clientId: CLIENT_ID,
      serverId: this.serverId,
      clientKexInit: this.ourKexInit,
      serverKexInit: this.serverKexInit,
      hostKeyBlob: blob,
      clientPublic: eph.publicRaw,
      serverPublic,
      secret,
    });
    let ok: boolean;
    try {
      ok = await verifySignature(neg.hostKeyAlgorithm, blob, signature, hash);
    } catch (e) {
      if (e instanceof HostKeyError || e instanceof WireError) throw new SshError('host-key', `host key check failed: ${e.message}`);
      throw e;
    }
    if (!ok) throw new SshError('host-key', 'host key signature is invalid');
    if (this.hostKeyBlob) {
      if (!equalBytes(this.hostKeyBlob, blob)) throw new SshError('host-key', 'the host key changed during rekeying');
    } else {
      const info = await hostKeyInfo(neg.hostKeyAlgorithm, blob);
      if (!(await this.verifyHostKey(info))) throw new SshError('host-key', `host key ${info.fingerprint} was rejected`);
      this.hostKeyBlob = blob;
    }
    this.sessionId ??= hash;
    const d = await deriveKeys(secret, hash, this.sessionId);
    this.keys = { send: await gcmState(d.keyC2S, d.ivC2S), recv: await gcmState(d.keyS2C, d.ivS2C) };
    const send = this.keys.send;
    const strict = this.strict;
    void this.chain_(async () => {
      await this.writePacket(Uint8Array.of(MSG.NEWKEYS));
      this.sender.install(send, strict);
    }).catch(() => {});
  }

  private onNewKeys(): void {
    if (!this.keys) throw new SshError('protocol', 'unexpected NEWKEYS');
    this.receiver.install(this.keys.recv, this.strict);
    this.keys = null;
    this.endKex();
    if (!this.firstKexDone) {
      this.firstKexDone = true;
      this.readyResolve();
    }
  }
}
