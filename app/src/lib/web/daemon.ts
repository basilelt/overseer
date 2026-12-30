import '../i18n/parts/webssh.use';
import { eventBatcher } from '../daemon/event-batch';
import { DaemonError, daemonError, type ConnectOptions, type DaemonClient, type TermIO } from '../daemon/client';
import { backoffMs } from '../conn';
import { t } from '../i18n.svelte';
import type { ConnState, DaemonEvent, DeviceKey, Forward, HostTarget, LocalNetworkReport, PlatformInfo, PortSettings, PortsState, SavedHost, SshHost, UploadProgress, UploadResult } from '../types';
import { COMMAND, LineWaiter, isBanner, isHello, parseHello } from './bootstrap';
import { utf8, text } from './bytes';
import { FATAL_CODES, WebError, errorCode, type WebErrorCode } from './errors';
import { openSse, request, type Sse } from './http';
import { Mux, MuxOpenError, type ByteChannel } from './mux';
import { connectRelay, relayUrl } from './relay';
import { sshConnect as realSshConnect } from './ssh';
import { SshError } from './ssh/errors';
import type { RawTransport, SshChannel, SshSession } from './ssh/types';
import { HostKeys } from './hostkeys';
import { KeyStore } from './keystore';
import { idbKV, type KV } from './store';
import { openWs } from './wsframe';
import { errorText } from '../error-text';

export interface WebDeps {
  kv: KV;
  relay: (url: string) => Promise<RawTransport>;
  ssh: typeof realSshConnect;
  sleep: (ms: number, wake: Promise<void>) => Promise<void>;
  visible: () => boolean;
  phone: () => boolean;
}

const wakeable = (ms: number, wake: Promise<void>) =>
  new Promise<void>((resolve) => {
    const t = setTimeout(resolve, ms);
    void wake.then(() => {
      clearTimeout(t);
      resolve();
    });
  });

export function defaultDeps(): WebDeps {
  return {
    kv: idbKV(),
    relay: connectRelay,
    ssh: realSshConnect,
    sleep: wakeable,
    visible: () => typeof document === 'undefined' || document.visibilityState !== 'hidden',
    phone: () => typeof matchMedia !== 'undefined' && matchMedia('(max-width: 700px)').matches,
  };
}

export const UP_WAIT_MS = 20_000;
export const SETUP_MS = 30_000;

export function pinId(h: Pick<SavedHost, 'host' | 'port' | 'relay'>): string {
  let via = '';
  try {
    via = h.relay ? `${new URL(h.relay).host}/` : '';
  } catch {}
  return `${via}${h.host}:${h.port}`;
}
export const PROBE_MS = 5_000;
export const BACKGROUND_DELAY_MS = 200;
export const BATCH_MAX = 64 * 1024;

class Fatal extends Error {}

interface Link {
  mux: Mux;
  session: SshSession;
}

const SSH_CODES: Record<Exclude<SshError['code'], 'auth'>, WebErrorCode> = {
  'host-key': 'hostKeyDeclined',
  protocol: 'sshProtocol',
  closed: 'sshClosed',
  unsupported: 'sshUnsupported',
  channel: 'sshChannel',
};

export function describeSshError(host: SavedHost, e: unknown): { message: string; fatal: boolean; code?: WebErrorCode } {
  if (e instanceof SshError) {
    const code: WebErrorCode = e.code === 'auth' ? 'deviceKey' : SSH_CODES[e.code];
    const message = new WebError(code, { host: e.code === 'auth' ? host.host : `${host.host}:${host.port}`, detail: e.message }).message;
    return { message, fatal: FATAL_CODES.includes(code), code };
  }
  const code = errorCode(e);
  return { message: errorText(e), fatal: e instanceof Fatal || (code !== undefined && FATAL_CODES.includes(code)), code };
}

export class WebDaemon implements DaemonClient {
  readonly kind = 'web' as const;
  private readonly keys: KeyStore;
  private readonly known: HostKeys;
  private target: HostTarget | null = null;
  private onState: ((s: ConnState) => void) | null = null;
  private link: Link | null = null;
  private gen = 0;
  private failed = false;
  private waiters: ((l: Link | null) => void)[] = [];
  private prompts = new Map<number, (a: string | null) => void>();
  private promptId = 0;
  private answeredAt = -Infinity;
  private wakeNow: (() => void) | null = null;
  private retrying = false;
  private stash = new Map<string, { name: string; bytes: Uint8Array }>();
  private stashId = 0;
  private downs = new Set<() => void>();
  private breakLink: ((l: Link) => void) | null = null;

  constructor(private readonly d: WebDeps = defaultDeps()) {
    this.keys = new KeyStore(d.kv);
    this.known = new HostKeys(d.kv);
  }

  private emit(s: ConnState): void {
    this.onState?.(s);
  }

  async connect(target: HostTarget, onState: (s: ConnState) => void, _opts: ConnectOptions = {}): Promise<void> {
    await this.teardown();
    const gen = ++this.gen;
    this.failed = false;
    this.target = target;
    this.onState = onState;
    const host = (await this.savedHosts()).find((h) => h.id === target.host);
    if (!host) throw new DaemonError(404, new WebError('unknownServer').message);
    try {
      const link = await this.establish(host, target, gen, true);
      if (gen !== this.gen) return link.mux.close();
      this.adopt(link, host, target, gen);
      this.emit({ phase: 'connected', target, version: await this.version().catch(() => undefined) });
    } catch (e) {
      const { message, code } = describeSshError(host, e);
      if (gen === this.gen) this.emit({ phase: 'error', target, error: message, errorCode: code });
      throw new DaemonError(0, message);
    }
  }

  private async version(): Promise<string | undefined> {
    const v = await this.request<{ version?: string }>('GET', '/v1/version');
    return v.version;
  }

  private adopt(link: Link, host: SavedHost, target: HostTarget, gen: number): void {
    this.link = link;
    const dead = () => {
      if (this.link !== link) return;
      this.link = null;
      link.mux.close();
      link.session.close();
      for (const f of [...this.downs]) f();
      void this.reconnect(host, target, gen);
    };
    link.mux.onDead = dead;
    link.session.onClose = dead;
    this.breakLink = (l) => l === link && dead();
    const ws = this.waiters;
    this.waiters = [];
    for (const w of ws) w(link);
  }

  private async establish(host: SavedHost, target: HostTarget, gen: number, interactive: boolean): Promise<Link> {
    const cleanup: (() => void)[] = [];
    let timer: ReturnType<typeof setTimeout> | undefined;
    const stalled = new Promise<never>((_, reject) => {
      const arm = (ms = SETUP_MS) => {
        timer = setTimeout(() => {
          if (this.prompts.size) return arm();
          const left = this.answeredAt + SETUP_MS - performance.now();
          if (left > 0) return arm(left);
          for (const f of cleanup) f();
          reject(new WebError('timeout', { host: host.host }));
        }, ms);
      };
      arm();
    });
    try {
      return await Promise.race([this.dial(host, target, gen, interactive, cleanup), stalled]);
    } finally {
      clearTimeout(timer);
    }
  }

  private async dial(host: SavedHost, target: HostTarget, gen: number, interactive: boolean, cleanup: (() => void)[]): Promise<Link> {
    if (!this.retrying) this.emit({ phase: 'connecting', target });
    const key = await this.keys.ensure();
    const base = host.relay?.trim();
    if (!base) throw new WebError('noRelay');
    const transport = await this.d.relay(relayUrl(base, host.host, host.port));
    cleanup.push(() => transport.close());
    if (gen !== this.gen) {
      transport.close();
      throw new WebError('cancelled');
    }
    let session: SshSession;
    try {
      session = await this.d.ssh(transport, {
        user: host.user,
        key: this.keys.signing(key),
        verifyHostKey: (info) => this.verify(host, target, info, interactive),
      });
      cleanup.push(() => session.close());
    } catch (e) {
      transport.close();
      throw e;
    }
    try {
      return await this.start(host, target, session);
    } catch (e) {
      session.close();
      throw e;
    }
  }

  private async verify(host: SavedHost, target: HostTarget, info: { algorithm: string; fingerprint: string }, interactive: boolean): Promise<boolean> {
    const id = pinId(host);
    const seen = await this.known.get(id);
    if (seen?.fingerprint === info.fingerprint) return true;
    if (seen) throw new WebError('hostKeyChanged', { host: `${host.host}:${host.port}`, now: info.fingerprint, was: seen.fingerprint });
    const others = await this.known.elsewhere(id);
    const other = others.find((o) => o.fingerprint !== info.fingerprint);
    if (others.length && !other) {
      await this.known.put(id, { algorithm: info.algorithm, fingerprint: info.fingerprint });
      return true;
    }
    if (!interactive) return false;
    const answer = await this.ask({
      kind: 'hostkey',
      warning: other && t('webssh.host.otherRelay', { host: `${host.host}:${host.port}`, relay: other.relay || t('webssh.host.earlierRelay'), was: other.fingerprint }),
      text: t('webssh.host.prompt', { host: `${host.host}:${host.port}`, fingerprint: info.fingerprint }),
      fingerprint: info.fingerprint,
      host: `${host.host}:${host.port}`,
    }, target);
    if (!answer || !/^y/i.test(answer)) return false;
    await this.known.put(id, { algorithm: info.algorithm, fingerprint: info.fingerprint });
    return true;
  }

  private ask(p: { kind: 'hostkey'; warning?: string; text: string; fingerprint: string; host: string }, target: HostTarget): Promise<string | null> {
    const id = ++this.promptId;
    return new Promise((resolve) => {
      this.prompts.set(id, (a) => {
        this.prompts.delete(id);
        this.answeredAt = performance.now();
        this.emit({ phase: 'connecting', target });
        resolve(a);
      });
      this.emit({ phase: 'connecting', target, prompt: { id, ...p } });
    });
  }

  async answerPrompt(id: number, answer: string | null): Promise<void> {
    this.prompts.get(id)?.(answer);
  }

  private async start(host: SavedHost, target: HostTarget, session: SshSession): Promise<Link> {
    this.emit({ phase: 'checking', target });
    const ch = await session.exec(COMMAND);
    ch.onStderr = () => {};
    const hello = await this.waitFor(ch, isHello, new WebError('noAnswer'));
    const h = parseHello(hello.line);
    if (!h || h.kind === 'error') throw h?.kind === 'error' ? new Fatal(h.message) : new WebError('badAnswer', { host: host.host, line: hello.line.slice(0, 120) });
    if (!h.version) throw new WebError('notInstalled', { platform: h.platform });
    this.emit({ phase: 'starting', target, detail: h.platform });
    await ch.write(utf8('RUN\n'));
    const banner = await this.waitFor(ch, isBanner, new WebError('noDaemon'), hello.rest);
    if (banner.line.startsWith('SB:ERROR ')) throw new Fatal(banner.line.slice(9));
    const mux = new Mux(ch as unknown as ByteChannel, banner.rest, this.d.visible);
    return { mux, session };
  }

  private waitFor(ch: SshChannel, done: (l: string) => boolean, onClose: Error, first?: Uint8Array): Promise<{ line: string; rest: Uint8Array }> {
    return new Promise((resolve, reject) => {
      const lines = new LineWaiter(done);
      const check = (d: Uint8Array) => {
        const r = lines.push(d);
        if (!r) return;
        ch.onData = null;
        ch.onClose = null;
        resolve(r);
      };
      ch.onData = check;
      ch.onClose = () => reject(onClose);
      if (first?.length) check(first);
    });
  }

  private async reconnect(host: SavedHost, target: HostTarget, gen: number): Promise<void> {
    for (let attempt = 0; gen === this.gen; attempt++) {
      this.emit({ phase: 'reconnecting', target, attempt: attempt + 1 });
      const wake = new Promise<void>((r) => (this.wakeNow = r));
      await this.d.sleep(attempt ? backoffMs(attempt) : 0, wake);
      this.wakeNow = null;
      if (gen !== this.gen) return;
      this.retrying = true;
      try {
        const link = await this.establish(host, target, gen, false);
        this.retrying = false;
        if (gen !== this.gen) return link.mux.close();
        this.adopt(link, host, target, gen);
        this.emit({ phase: 'connected', target });
        return;
      } catch (e) {
        this.retrying = false;
        const { message, fatal, code } = describeSshError(host, e);
        if (fatal) {
          this.failed = true;
          this.emit({ phase: 'error', target, error: message, errorCode: code });
          const ws = this.waiters;
          this.waiters = [];
          for (const w of ws) w(null);
          return;
        }
      }
    }
  }

  private async up(): Promise<Link> {
    if (this.link) return this.link;
    if (!this.target || this.failed) throw new DaemonError(0, new WebError('notConnected').message);
    return new Promise<Link>((resolve, reject) => {
      const t = setTimeout(() => {
        this.waiters = this.waiters.filter((w) => w !== done);
        reject(new DaemonError(0, new WebError('notReachable').message));
      }, UP_WAIT_MS);
      const done = (l: Link | null) => {
        clearTimeout(t);
        if (l) resolve(l);
        else reject(new DaemonError(0, new WebError('notConnected').message));
      };
      this.waiters.push(done);
    });
  }

  private async teardown(): Promise<void> {
    this.gen++;
    const l = this.link;
    this.link = null;
    for (const [id, p] of this.prompts) {
      this.prompts.delete(id);
      p(null);
    }
    this.wakeNow?.();
    const ws = this.waiters;
    this.waiters = [];
    for (const w of ws) w(null);
    for (const f of [...this.downs]) f();
    if (l) {
      l.mux.onDead = null;
      l.session.onClose = null;
      l.mux.close();
      l.session.close();
    }
  }

  async disconnect(): Promise<void> {
    await this.teardown();
    this.target = null;
  }

  async wake(): Promise<void> {
    if (!this.target) return;
    if (!this.link) return this.wakeNow?.();
    const l = this.link;
    const pong = new Promise<boolean>((resolve) => {
      l.mux.onPong = () => resolve(true);
      setTimeout(() => resolve(false), PROBE_MS);
    });
    l.mux.ping();
    if (!(await pong) && this.link === l) l.mux.close();
  }

  async request<T = unknown>(method: string, path: string, body?: unknown): Promise<T> {
    const link = await this.up();
    const { mux } = link;
    const headers: [string, string][] = body === undefined || body === null ? [] : [['Content-Type', 'application/json']];
    let res;
    try {
      res = await request(mux, method, path, headers, body === undefined || body === null ? undefined : JSON.stringify(body));
    } catch (e) {
      if (e instanceof MuxOpenError) this.breakLink?.(link);
      throw new DaemonError(0, errorText(e));
    }
    const raw = text(res.body);
    let parsed: unknown = null;
    if (raw) {
      try {
        parsed = JSON.parse(raw);
      } catch {
        parsed = raw;
      }
    }
    if (res.status >= 400) throw daemonError(res.status, parsed);
    return parsed as T;
  }

  async fetchBytes(path: string): Promise<ArrayBuffer> {
    const link = await this.up();
    const { mux } = link;
    let res;
    try {
      res = await request(mux, 'GET', path);
    } catch (e) {
      if (e instanceof MuxOpenError) this.breakLink?.(link);
      throw new DaemonError(0, errorText(e));
    }
    if (res.status >= 400) {
      const raw = text(res.body);
      let msg = `HTTP ${res.status}`;
      try {
        msg = String((JSON.parse(raw) as { error?: string }).error ?? msg);
      } catch {}
      throw new DaemonError(res.status, msg);
    }
    return res.body.buffer.slice(res.body.byteOffset, res.body.byteOffset + res.body.byteLength) as ArrayBuffer;
  }

  subscribe(onEvent: (e: DaemonEvent) => void, onBatch?: (events: DaemonEvent[]) => void): () => void {
    const batcher = eventBatcher<DaemonEvent>(onBatch ?? ((events) => events.forEach(onEvent)));
    let stopped = false;
    let sse: Sse | null = null;
    let lastId: string | undefined;
    const run = async () => {
      for (let fails = 0; !stopped; ) {
        let l: Link;
        try {
          l = await this.up();
        } catch {
          await this.d.sleep(backoffMs(fails++), new Promise(() => {}));
          continue;
        }
        const ended = new Promise<boolean>((resolve) => {
          const drop = () => resolve(false);
          this.downs.add(drop);
          openSse(
            l.mux,
            lastId,
            (e) => {
              if (typeof e.id === 'string') lastId = e.id;
              batcher.push(e as unknown as DaemonEvent);
            },
            (ok) => {
              this.downs.delete(drop);
              resolve(ok);
            },
          ).then(
            (s) => {
              sse = s;
              if (stopped) s.close();
            },
            (e: unknown) => {
              if (e instanceof MuxOpenError) this.breakLink?.(l);
              this.downs.delete(drop);
              resolve(false);
            },
          );
        });
        const ok = await ended;
        sse = null;
        fails = ok ? 0 : fails + 1;
        if (!stopped) await this.d.sleep(ok ? 0 : backoffMs(fails), new Promise(() => {}));
      }
    };
    void run();
    return () => {
      stopped = true;
      batcher.stop();
      (sse as Sse | null)?.close();
    };
  }

  async attachTerm(termId: string, onData: (bytes: Uint8Array) => void, onClose?: () => void): Promise<TermIO> {
    const { mux } = await this.up();
    let pending: Uint8Array[] = [];
    let size = 0;
    let background = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const flush = () => {
      clearTimeout(timer);
      timer = undefined;
      if (!size) return;
      const all = new Uint8Array(size);
      let at = 0;
      for (const p of pending) {
        all.set(p, at);
        at += p.length;
      }
      pending = [];
      size = 0;
      onData(all);
    };
    let closed = false;
    const ws = await openWs(mux, `/v1/terms/${encodeURIComponent(termId)}/io`, {
      onMessage: (b) => {
        if (!background) return onData(b);
        pending.push(b);
        size += b.length;
        if (size >= BATCH_MAX) flush();
        else timer ??= setTimeout(flush, BACKGROUND_DELAY_MS);
      },
      onClose: () => {
        flush();
        if (!closed) onClose?.();
      },
    }).catch((e: unknown) => {
      throw new DaemonError(/\b404\b|not found/i.test(String((e as Error)?.message)) ? 404 : 0, errorText(e));
    });
    const dropped = () => ws.close();
    this.downs.add(dropped);
    return {
      write: (data) => ws.send(utf8(data)),
      resize: (cols, rows, cell) => ws.send(JSON.stringify({ resize: { cols, rows, cellWidth: cell?.width, cellHeight: cell?.height }, client: this.d.phone() ? 'phone' : 'desktop' })),
      background: (on) => {
        background = on;
        if (!on) flush();
      },
      close: () => {
        closed = true;
        this.downs.delete(dropped);
        flush();
        ws.close();
      },
    };
  }

  async dropSlots(): Promise<void> {}

  async sshHosts(): Promise<SshHost[]> {
    return [];
  }

  watchPorts(onState: (s: PortsState) => void): () => void {
    onState({ remote: true, detected: [], forwards: [] });
    return () => {};
  }

  async configurePorts(_s: PortSettings): Promise<void> {}

  async forwardPort(_remotePort: number, _localPort?: number | null): Promise<Forward> {
    throw new DaemonError(501, new WebError('noPortForward').message);
  }

  async unforwardPort(_remotePort: number): Promise<void> {}

  async localNetworkStatus(): Promise<LocalNetworkReport> {
    return { status: 'notApplicable', addresses: [], private: false };
  }

  async openLocalNetworkSettings(): Promise<void> {}

  async platform(): Promise<PlatformInfo> {
    return { os: 'web', mobile: true };
  }

  async restartServer(): Promise<void> {
    throw new DaemonError(501, new WebError('noRestart').message);
  }

  async deviceKey(): Promise<DeviceKey> {
    return this.keys.describe(await this.keys.ensure());
  }

  async newDeviceKey(_kind: string): Promise<DeviceKey> {
    return this.keys.describe(await this.keys.replace());
  }

  async importDeviceKey(pem: string): Promise<DeviceKey> {
    return this.keys.describe(await this.keys.import(pem));
  }

  async forgetPreviousDeviceKey(): Promise<DeviceKey> {
    return this.deviceKey();
  }

  async sendDeviceKey(_id: string): Promise<DeviceKey> {
    throw new DaemonError(501, new WebError('noKeyPush').message);
  }

  async removeOldDeviceKey(_id: string): Promise<DeviceKey> {
    throw new DaemonError(501, new WebError('noKeyRemove').message);
  }

  async savedHosts(): Promise<SavedHost[]> {
    return (await this.d.kv.get<SavedHost[]>('meta', 'hosts')) ?? [];
  }

  async saveHost(host: SavedHost): Promise<SavedHost[]> {
    const all = await this.savedHosts();
    const next = { ...host, id: host.id || crypto.randomUUID().slice(0, 8), auth: 'key' as const, rememberPassword: false, jump: null };
    const at = all.findIndex((h) => h.id === next.id);
    if (at >= 0) all[at] = next;
    else all.push(next);
    await this.d.kv.put('meta', 'hosts', all);
    return all;
  }

  async deleteHost(id: string): Promise<SavedHost[]> {
    const all = (await this.savedHosts()).filter((h) => h.id !== id);
    await this.d.kv.put('meta', 'hosts', all);
    return all;
  }

  async forgetHostKey(id: string): Promise<void> {
    const h = (await this.savedHosts()).find((x) => x.id === id);
    if (h) await this.known.forget(pinId(h));
  }

  async copyText(t: string): Promise<void> {
    await navigator.clipboard.writeText(t);
  }

  async pasteText(): Promise<string> {
    return navigator.clipboard.readText();
  }

  async savePaste(name: string, bytes: Uint8Array): Promise<string> {
    const id = `web-upload:${++this.stashId}/${name}`;
    this.stash.set(id, { name, bytes });
    return id;
  }

  async uploadFile(path: string, onProgress?: (p: UploadProgress) => void): Promise<UploadResult> {
    const f = this.stash.get(path);
    if (!f) throw new DaemonError(400, new WebError('pickFile').message);
    this.stash.delete(path);
    const { mux } = await this.up();
    onProgress?.({ sent: 0, total: f.bytes.length });
    let res;
    try {
      res = await request(mux, 'POST', `/v1/uploads?name=${encodeURIComponent(f.name)}`, [['Content-Type', 'application/octet-stream']], f.bytes);
    } catch (e) {
      throw new DaemonError(0, errorText(e));
    }
    const body = text(res.body);
    if (res.status >= 400) {
      let msg = `HTTP ${res.status}`;
      try {
        msg = String((JSON.parse(body) as { error?: string }).error ?? msg);
      } catch {}
      throw new DaemonError(res.status, msg);
    }
    onProgress?.({ sent: f.bytes.length, total: f.bytes.length });
    return JSON.parse(body) as UploadResult;
  }

  async saveDownload(name: string, bytes: Uint8Array): Promise<string> {
    const url = URL.createObjectURL(new Blob([bytes as BlobPart]));
    const a = Object.assign(document.createElement('a'), { href: url, download: name });
    a.click();
    setTimeout(() => URL.revokeObjectURL(url), 0);
    return name;
  }
}
