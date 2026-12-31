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
  relay: (url: string, signal?: AbortSignal) => Promise<RawTransport>;
  ssh: typeof realSshConnect;
  sleep: (ms: number, wake: Promise<void>) => Promise<void>;
  visible: () => boolean;
  online: () => boolean;
  phone: () => boolean;
}

export const wakeable = (ms: number, wake: Promise<void>) =>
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
    relay: (url, signal) => connectRelay(url, signal),
    ssh: realSshConnect,
    sleep: wakeable,
    visible: () => typeof document === 'undefined' || document.visibilityState !== 'hidden',
    online: () => typeof navigator === 'undefined' || navigator.onLine !== false,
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
export const STEADY_MS = 10_000;
export const STREAM_MS = 1_000;
export const BACKGROUND_DELAY_MS = 200;
export const BATCH_MAX = 64 * 1024;

interface Link {
  mux: Mux;
  session: SshSession;
}

interface Dial {
  interactive: boolean;
  over: boolean;
  opened: (() => void)[];
  say: (s: ConnState) => void;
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
  return { message: errorText(e), fatal: code !== undefined && FATAL_CODES.includes(code), code };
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
  private nudges = new Set<() => void>();
  private woken = false;
  private probe: { link: Link; done: Promise<void> } | null = null;
  private abortDial: (() => void) | null = null;
  private hurryDial: (() => void) | null = null;
  private hurried = false;
  private flaps = 0;
  private subs = 0;
  private live = false;
  private answeredAt = -Infinity;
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

  private resumed(): void {
    if (this.live || !this.target) return;
    this.live = true;
    this.emit({ phase: 'connected', target: this.target });
  }

  private async pause(ms: number | null): Promise<void> {
    let nudge!: () => void;
    const wake = new Promise<void>((r) => (nudge = r));
    this.nudges.add(nudge);
    await (ms === null ? wake : this.d.sleep(ms, wake));
    this.nudges.delete(nudge);
  }

  private nudge(): void {
    for (const f of [...this.nudges]) f();
  }

  async connect(target: HostTarget, onState: (s: ConnState) => void, _opts: ConnectOptions = {}): Promise<void> {
    this.teardown();
    const gen = ++this.gen;
    this.failed = false;
    this.flaps = 0;
    this.target = target;
    this.onState = onState;
    const host = (await this.savedHosts()).find((h) => h.id === target.host);
    if (gen !== this.gen) throw new DaemonError(0, new WebError('cancelled').message);
    if (!host) throw new DaemonError(404, new WebError('unknownServer').message);
    try {
      const link = await this.establish(host, target, gen, true);
      this.adopt(link, host, target, gen);
      const version = await this.version().catch(() => undefined);
      if (gen !== this.gen) throw new WebError('cancelled');
      if (this.link !== link) return;
      this.live = true;
      this.emit({ phase: 'connected', target, version });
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
    if (gen !== this.gen) {
      link.mux.close();
      link.session.close();
      throw new WebError('cancelled');
    }
    const since = Date.now();
    this.link = link;
    const dead = () => {
      if (this.link !== link) return;
      this.link = null;
      this.live = false;
      this.flaps = Date.now() - since < STEADY_MS ? this.flaps + 1 : 0;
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
    this.nudge();
    if (link.mux.closed) dead();
  }

  private async establish(host: SavedHost, target: HostTarget, gen: number, interactive: boolean): Promise<Link> {
    const dial: Dial = { interactive, over: false, opened: [], say: (s) => dial.over || this.emit(s) };
    let timer: ReturnType<typeof setTimeout> | undefined;
    let abort!: () => void;
    const stopped = new Promise<never>((_, reject) => {
      const stop = (e: Error) => {
        dial.over = true;
        for (const f of dial.opened) f();
        reject(e);
      };
      const arm = (ms = SETUP_MS) => {
        timer = setTimeout(() => {
          if (this.prompts.size) return arm();
          const left = this.answeredAt + SETUP_MS - performance.now();
          if (left > 0) return arm(left);
          stop(new WebError('timeout', { host: host.host }));
        }, ms);
      };
      arm();
      abort = () => stop(new WebError('cancelled'));
    });
    this.abortDial = abort;
    this.hurryDial = interactive
      ? null
      : () => {
          this.hurryDial = null;
          clearTimeout(timer);
          timer = setTimeout(abort, PROBE_MS);
        };
    if (this.hurried) this.hurryDial?.();
    this.hurried = false;
    try {
      const link = await Promise.race([this.dial(host, target, dial), stopped]);
      if (gen !== this.gen) abort();
      return dial.over ? await stopped : link;
    } finally {
      clearTimeout(timer);
      if (this.abortDial === abort) this.abortDial = this.hurryDial = null;
    }
  }

  private keep(dial: Dial, close: () => void): void {
    if (dial.over) {
      close();
      throw new WebError('cancelled');
    }
    dial.opened.push(close);
  }

  private async dial(host: SavedHost, target: HostTarget, dial: Dial): Promise<Link> {
    if (dial.interactive) dial.say({ phase: 'connecting', target });
    const key = await this.keys.ensure();
    const base = host.relay?.trim();
    if (!base) throw new WebError('noRelay');
    const url = relayUrl(base, host.host, host.port);
    const ctl = new AbortController();
    this.keep(dial, () => ctl.abort());
    const transport = await this.d.relay(url, ctl.signal);
    this.keep(dial, () => transport.close());
    let session: SshSession;
    try {
      session = await this.d.ssh(transport, {
        user: host.user,
        key: this.keys.signing(key),
        verifyHostKey: (info) => this.verify(host, target, info, dial),
      });
    } catch (e) {
      transport.close();
      throw e;
    }
    this.keep(dial, () => session.close());
    try {
      return await this.start(host, target, session, dial);
    } catch (e) {
      session.close();
      throw e;
    }
  }

  private async verify(host: SavedHost, target: HostTarget, info: { algorithm: string; fingerprint: string }, dial: Dial): Promise<boolean> {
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
    if (!dial.interactive) return false;
    const answer = await this.ask({
      kind: 'hostkey',
      warning: other && t('webssh.host.otherRelay', { host: `${host.host}:${host.port}`, relay: other.relay || t('webssh.host.earlierRelay'), was: other.fingerprint }),
      text: t('webssh.host.prompt', { host: `${host.host}:${host.port}`, fingerprint: info.fingerprint }),
      fingerprint: info.fingerprint,
      host: `${host.host}:${host.port}`,
    }, target, dial);
    if (!answer || !/^y/i.test(answer)) return false;
    await this.known.put(id, { algorithm: info.algorithm, fingerprint: info.fingerprint });
    return true;
  }

  private ask(p: { kind: 'hostkey'; warning?: string; text: string; fingerprint: string; host: string }, target: HostTarget, dial: Dial): Promise<string | null> {
    const id = ++this.promptId;
    return new Promise((resolve) => {
      this.prompts.set(id, (a) => {
        this.prompts.delete(id);
        this.answeredAt = performance.now();
        dial.say({ phase: 'connecting', target });
        resolve(a);
      });
      dial.say({ phase: 'connecting', target, prompt: { id, ...p } });
    });
  }

  async answerPrompt(id: number, answer: string | null): Promise<void> {
    this.prompts.get(id)?.(answer);
  }

  private async start(host: SavedHost, target: HostTarget, session: SshSession, dial: Dial): Promise<Link> {
    if (dial.interactive) dial.say({ phase: 'checking', target });
    let gone = false;
    const lost = () => (gone = true);
    session.onClose = lost;
    const ch = await session.exec(COMMAND);
    ch.onStderr = () => {};
    const hello = await this.waitFor(ch, isHello, new WebError('noAnswer'), lost);
    const h = parseHello(hello.line);
    if (!h || h.kind === 'error') throw h?.kind === 'error' ? new Error(h.message) : new WebError('badAnswer', { host: host.host, line: hello.line.slice(0, 120) });
    if (!h.version) throw new WebError('notInstalled', { platform: h.platform });
    if (dial.interactive) dial.say({ phase: 'starting', target, detail: h.platform });
    await ch.write(utf8('RUN\n'));
    if (gone) throw new WebError('noDaemon');
    const banner = await this.waitFor(ch, isBanner, new WebError('noDaemon'), lost, hello.rest);
    if (banner.line.startsWith('SB:ERROR ')) throw new Error(banner.line.slice(9));
    const mux = new Mux(ch as unknown as ByteChannel, banner.rest, this.d.visible);
    if (gone) mux.close();
    return { mux, session };
  }

  private waitFor(ch: SshChannel, done: (l: string) => boolean, onClose: Error, lost: () => void, first?: Uint8Array): Promise<{ line: string; rest: Uint8Array }> {
    return new Promise((resolve, reject) => {
      const lines = new LineWaiter(done);
      const check = (d: Uint8Array) => {
        const r = lines.push(d);
        if (!r) return;
        ch.onData = null;
        ch.onClose = lost;
        resolve(r);
      };
      ch.onData = check;
      ch.onClose = () => reject(onClose);
      if (first?.length) check(first);
    });
  }

  private async reconnect(host: SavedHost, target: HostTarget, gen: number): Promise<void> {
    this.woken = false;
    for (let attempt = Math.max(1, this.flaps), wait = attempt - 1; gen === this.gen; attempt++, wait++) {
      this.emit({ phase: 'reconnecting', target, attempt });
      if (wait && !this.woken) await this.pause(backoffMs(wait));
      while (gen === this.gen && (!this.d.visible() || (wait && !this.woken && !this.d.online()))) await this.pause(null);
      if (gen !== this.gen) return;
      if (this.woken) wait = 0;
      this.woken = false;
      try {
        const link = await this.establish(host, target, gen, false);
        this.adopt(link, host, target, gen);
        if (!this.subs && this.link === link) this.resumed();
        return;
      } catch (e) {
        if (gen !== this.gen) return;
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

  private teardown(): void {
    this.gen++;
    const l = this.link;
    this.link = null;
    this.live = false;
    this.abortDial?.();
    for (const [id, p] of this.prompts) {
      this.prompts.delete(id);
      p(null);
    }
    this.nudge();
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
    this.teardown();
    this.target = null;
  }

  async wake(): Promise<void> {
    if (!this.target) return;
    this.woken = true;
    this.nudge();
    this.hurried = !this.abortDial;
    this.hurryDial?.();
    const link = this.link;
    if (!link) return;
    if (this.probe?.link !== link) this.probe = { link, done: this.check(link) };
    const probe = this.probe;
    await probe.done;
    if (this.probe === probe) this.probe = null;
  }

  private async check(l: Link): Promise<void> {
    const pong = await new Promise<boolean>((resolve) => {
      const t = setTimeout(() => resolve(false), PROBE_MS);
      l.mux.onPong = () => {
        clearTimeout(t);
        resolve(true);
      };
      l.mux.ping();
    });
    l.mux.onPong = null;
    if (pong) this.hurried = false;
    if (!pong && this.link === l) l.mux.close();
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
    this.subs++;
    const run = async () => {
      for (let fails = 0; !stopped; ) {
        const l = this.link;
        if (!l) {
          await this.pause(null);
          continue;
        }
        let since = Infinity;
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
            () => {
              since = Date.now();
              if (!stopped && this.link === l) this.resumed();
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
        fails = ok && Date.now() - since >= STREAM_MS ? 0 : fails + 1;
        if (stopped || this.link !== l) continue;
        this.live = false;
        this.emit({ phase: 'reconnecting', target: this.target!, attempt: fails || 1 });
        if (fails) await this.pause(backoffMs(fails));
        while (!stopped && this.link === l && !(this.d.visible() && this.d.online())) await this.pause(null);
      }
    };
    void run();
    return () => {
      if (stopped) return;
      stopped = true;
      this.subs--;
      batcher.stop();
      (sse as Sse | null)?.close();
      this.nudge();
    };
  }

  async attachTerm(termId: string, onData: (bytes: Uint8Array) => void, onClose?: () => void, onReplay?: (bytes: number) => void): Promise<TermIO> {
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
    let ended = false;
    let dropped: (() => void) | undefined;
    const ws = await openWs(mux, `/v1/terms/${encodeURIComponent(termId)}/io`, {
      onHead: (h) => {
        const n = h.headers.get('x-overseer-replay');
        if (n) onReplay?.(Number(n));
      },
      onMessage: (b) => {
        if (!background) return onData(b);
        pending.push(b);
        size += b.length;
        if (size >= BATCH_MAX) flush();
        else timer ??= setTimeout(flush, BACKGROUND_DELAY_MS);
      },
      onClose: () => {
        flush();
        ended = true;
        if (dropped) this.downs.delete(dropped);
        if (!closed) onClose?.();
      },
    }).catch((e: unknown) => {
      throw new DaemonError(/\b404\b|not found/i.test(String((e as Error)?.message)) ? 404 : 0, errorText(e));
    });
    dropped = () => ws.close();
    if (!ended) this.downs.add(dropped);
    return {
      write: (data) => ws.send(utf8(data)),
      resize: (cols, rows, cell) => ws.send(JSON.stringify({ resize: { cols, rows, cellWidth: cell?.width, cellHeight: cell?.height }, client: this.d.phone() ? 'phone' : 'desktop' })),
      background: (on) => {
        background = on;
        if (!on) flush();
      },
      close: () => {
        closed = true;
        if (dropped) this.downs.delete(dropped);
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
    if (this.target?.host === id) await this.disconnect();
    const all = (await this.savedHosts()).filter((h) => h.id !== id);
    await this.d.kv.put('meta', 'hosts', all);
    return all;
  }

  async forgetHostKey(id: string): Promise<void> {
    const h = (await this.savedHosts()).find((x) => x.id === id);
    if (h) await this.known.forget(pinId(h));
  }

  async copyText(text: string): Promise<void> {
    if (!navigator.clipboard) throw new Error(t('clipboard.blocked'));
    await navigator.clipboard.writeText(text);
  }

  async pasteText(): Promise<string> {
    if (!navigator.clipboard) throw new Error(t('clipboard.blocked'));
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
