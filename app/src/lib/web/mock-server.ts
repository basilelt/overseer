import { Buffered, concat, indexOf, text, utf8 } from './bytes';
import { BINARY, CLOSE_OP, FrameReader, TEXT } from './wsframe';
import { CLOSE, DATA, EOF, INITIAL_WINDOW, OPEN, OPEN_ERR, OPEN_OK, PING, PONG, WINDOW, encode, type ByteChannel } from './mux';
import { SshError } from './ssh/errors';
import type { HostKeyInfo, RawTransport, SshChannel, SshOptions, SshSession } from './ssh/types';

export interface ServerRequest {
  method: string;
  path: string;
  headers: Map<string, string>;
  body: Uint8Array;
}

export interface ServerReply {
  status?: number;
  headers?: Record<string, string>;
  body?: Uint8Array | string;
  chunked?: boolean;
  keep?: (push: (b: Uint8Array | string) => void, end: () => void) => void;
  upgrade?: (ws: ServerWs) => void;
  replay?: number;
}

export interface ServerWs {
  send(data: Uint8Array | string): void;
  close(): void;
  onMessage: ((op: number, data: Uint8Array) => void) | null;
}

export type Handler = (req: ServerRequest) => ServerReply | undefined;

export function pair(): [ByteChannel, ByteChannel] {
  const mk = (): ByteChannel & { peer?: ByteChannel; queue: Uint8Array[] } => ({
    queue: [],
    onData: null,
    onClose: null,
    write(d) {
      const peer = this.peer!;
      queueMicrotask(() => peer.onData?.(d.slice()));
      return Promise.resolve();
    },
    close() {
      queueMicrotask(() => this.peer?.onClose?.());
    },
  });
  const a = mk();
  const b = mk();
  a.peer = b;
  b.peer = a;
  return [a, b];
}

interface Slot {
  buf: Buffered;
  req: ServerRequest | null;
  need: number;
  ws: { reader: FrameReader; handle: ServerWs } | null;
  credit: number;
  done: boolean;
}

export class FakeProxy {
  private slots = new Map<number, Slot>();
  private input = new Buffered();
  opened: string[] = [];
  pings = 0;
  answerPings = true;
  refuseOpen = false;

  constructor(
    private readonly ch: ByteChannel,
    private readonly handler: Handler,
  ) {
    ch.onData = (d) => this.feed(d);
  }

  send(kind: number, id: number, payload: Uint8Array = new Uint8Array(0)): void {
    void this.ch.write(encode(kind, id, payload));
  }

  private feed(d: Uint8Array): void {
    this.input.push(d);
    while (this.input.length >= 9) {
      const h = this.input.peek();
      const v = new DataView(h.buffer, h.byteOffset);
      const len = v.getUint32(5);
      if (this.input.length < 9 + len) return;
      const f = this.input.take(9 + len);
      this.frame(f[0], v.getUint32(1), f.slice(9));
    }
  }

  private frame(kind: number, id: number, payload: Uint8Array): void {
    if (kind === PING) {
      this.pings++;
      if (this.answerPings) this.send(PONG, 0, payload);
      return;
    }
    if (kind === OPEN) {
      const target = text(payload);
      this.opened.push(target);
      if (this.refuseOpen) return this.send(OPEN_ERR, id, utf8('cannot reach the daemon'));
      if (target !== 'daemon') return this.send(OPEN_ERR, id, utf8(`unsupported target ${target}`));
      this.slots.set(id, { buf: new Buffered(), req: null, need: 0, ws: null, credit: INITIAL_WINDOW, done: false });
      return this.send(OPEN_OK, id);
    }
    const s = this.slots.get(id);
    if (!s) return;
    if (kind === CLOSE) return void this.slots.delete(id);
    if (kind === WINDOW) return;
    if (kind !== DATA) return;
    const win = new Uint8Array(4);
    new DataView(win.buffer).setUint32(0, payload.length);
    this.send(WINDOW, id, win);
    if (s.ws) return this.wsData(s, payload);
    s.buf.push(payload);
    this.request(id, s);
  }

  private request(id: number, s: Slot): void {
    if (!s.req) {
      const all = s.buf.peek();
      const end = indexOf(all, utf8('\r\n\r\n'));
      if (end < 0) return;
      const [line, ...rest] = text(all.subarray(0, end)).split('\r\n');
      const [method, path] = line.split(' ');
      const headers = new Map(rest.map((l) => [l.slice(0, l.indexOf(':')).toLowerCase(), l.slice(l.indexOf(':') + 1).trim()] as [string, string]));
      s.buf.take(end + 4);
      s.req = { method, path, headers, body: new Uint8Array(0) };
      s.need = Number(headers.get('content-length') ?? 0);
    }
    if (s.buf.length < s.need) return;
    s.req.body = s.buf.take(s.need).slice();
    s.need = 0;
    this.reply(id, s, s.req);
  }

  private reply(id: number, s: Slot, req: ServerRequest): void {
    const r = this.handler(req) ?? { status: 404, body: '{"error":"not found"}' };
    const reason = (code: number) => (code === 200 ? 'OK' : code === 101 ? 'Switching Protocols' : 'Status');
    if (r.upgrade) {
      this.send(DATA, id, utf8(`HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: x\r\n${r.replay === undefined ? '' : `X-Overseer-Replay: ${r.replay}\r\n`}\r\n`));
      const handle: ServerWs = {
        onMessage: null,
        send: (data) => this.send(DATA, id, serverFrame(typeof data === 'string' ? TEXT : BINARY, typeof data === 'string' ? utf8(data) : data)),
        close: () => {
          this.send(DATA, id, serverFrame(CLOSE_OP, new Uint8Array(0)));
          this.send(CLOSE, id);
        },
      };
      s.ws = { reader: new FrameReader(true), handle };
      r.upgrade(handle);
      return;
    }
    const status = r.status ?? 200;
    const body = typeof r.body === 'string' ? utf8(r.body) : (r.body ?? new Uint8Array(0));
    const headers = { ...(r.headers ?? {}) };
    if (r.keep) {
      this.send(DATA, id, utf8(`HTTP/1.1 ${status} ${reason(status)}\r\nContent-Type: text/event-stream\r\n${Object.entries(headers).map(([k, v]) => `${k}: ${v}\r\n`).join('')}Transfer-Encoding: chunked\r\n\r\n`));
      const chunk = (b: Uint8Array | string) => {
        const u = typeof b === 'string' ? utf8(b) : b;
        this.send(DATA, id, concat(utf8(`${u.length.toString(16)}\r\n`), u, utf8('\r\n')));
      };
      r.keep(chunk, () => {
        this.send(DATA, id, utf8('0\r\n\r\n'));
        this.send(EOF, id);
      });
      return;
    }
    let head = `HTTP/1.1 ${status} ${reason(status)}\r\n`;
    for (const [k, v] of Object.entries(headers)) head += `${k}: ${v}\r\n`;
    if (r.chunked) {
      head += 'Transfer-Encoding: chunked\r\n\r\n';
      const mid = Math.ceil(body.length / 2);
      const parts = [body.subarray(0, mid), body.subarray(mid)].filter((p) => p.length);
      this.send(DATA, id, concat(utf8(head), ...parts.flatMap((p) => [utf8(`${p.length.toString(16)}\r\n`), p, utf8('\r\n')]), utf8('0\r\n\r\n')));
    } else {
      head += `Content-Length: ${body.length}\r\n\r\n`;
      this.send(DATA, id, concat(utf8(head), body));
    }
    this.send(EOF, id);
  }

  private wsData(s: Slot, payload: Uint8Array): void {
    for (const f of s.ws!.reader.push(payload)) s.ws!.handle.onMessage?.(f.op, f.payload);
  }
}

function serverFrame(op: number, payload: Uint8Array): Uint8Array {
  const n = payload.length;
  const head = n < 126 ? Uint8Array.of(0x80 | op, n) : n < 65536 ? Uint8Array.of(0x80 | op, 126, n >> 8, n & 255) : null;
  if (!head) throw new Error('frame too large for the test server');
  return concat(head, payload);
}

export interface FakeSshOptions {
  handler: Handler;
  version?: string | null;
  hostKey?: HostKeyInfo;
  authFails?: boolean;
  hello?: string;
  onProxy?: (p: FakeProxy) => void;
  onSession?: (s: SshSession) => void;
  failTimes?: number;
}

export const FAKE_HOST_KEY: HostKeyInfo = { algorithm: 'ssh-ed25519', blob: new Uint8Array([1, 2, 3]), fingerprint: 'SHA256:fake' };

export function fakeSsh(o: FakeSshOptions): (t: RawTransport, opts: SshOptions) => Promise<SshSession> {
  return async (t, opts) => {
    if (o.failTimes && o.failTimes-- > 0) throw new Error('connection reset');
    const ok = await opts.verifyHostKey(o.hostKey ?? FAKE_HOST_KEY);
    if (!ok) throw new SshError('host-key', `host key ${FAKE_HOST_KEY.fingerprint} was rejected`);
    if (o.authFails) {
      throw new SshError('auth', 'publickey');
    }
    const session: SshSession = {
      onClose: null,
      close: () => session.onClose?.('closed'),
      async exec() {
        const [client, server] = pair();
        const ch = client as unknown as SshChannel;
        const chan = Object.assign(ch, {
          onStderr: null,
          onEof: null,
          sendEof() {},
        });
        void chan;
        let proxy: FakeProxy | null = null;
        server.onData = (d) => {
          if (text(d).startsWith('RUN') && !proxy) {
            void server.write(utf8('SB:MUX 1\n'));
            proxy = new FakeProxy(server, o.handler);
            o.onProxy?.(proxy);
          }
        };
        queueMicrotask(() => void server.write(utf8(o.hello ?? `SB:HELLO Linux x86_64 ${o.version === null ? '-' : (o.version ?? '0.40.5')}\n`)));
        return ch;
      },
    };
    t.onClose = () => session.onClose?.('transport closed');
    o.onSession?.(session);
    return session;
  };
}
