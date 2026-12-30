import { Buffered, concat, indexOf, text, utf8 } from './bytes';
import type { Mux } from './mux';

const CRLF2 = utf8('\r\n\r\n');
export const MAX_HEAD = 64 * 1024;
export const MAX_LINE = 4096;
export const MAX_EVENT = 4 * 1024 * 1024;

export interface Head {
  status: number;
  headers: Map<string, string>;
}

export interface Response extends Head {
  body: Uint8Array;
}

export function encodeRequest(method: string, path: string, headers: [string, string][] = [], body?: Uint8Array | string): Uint8Array {
  const payload = typeof body === 'string' ? utf8(body) : body;
  let head = `${method} ${path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n`;
  for (const [k, v] of headers) head += `${k}: ${v}\r\n`;
  if (payload) head += `Content-Length: ${payload.length}\r\n`;
  else if (method === 'POST' || method === 'PUT' || method === 'PATCH') head += 'Content-Length: 0\r\n';
  head += '\r\n';
  return payload ? concat(utf8(head), payload) : utf8(head);
}

export function parseHead(raw: string): Head {
  const [status, ...lines] = raw.split('\r\n');
  const m = /^HTTP\/1\.[01] (\d{3})/.exec(status);
  if (!m) throw new Error(`bad response: ${status.slice(0, 80)}`);
  const headers = new Map<string, string>();
  for (const l of lines) {
    const i = l.indexOf(':');
    if (i > 0) headers.set(l.slice(0, i).trim().toLowerCase(), l.slice(i + 1).trim());
  }
  return { status: Number(m[1]), headers };
}

export class HttpReader {
  head: Head | null = null;
  done = false;
  private buf = new Buffered();
  private left = -1;
  private chunked = false;
  private chunkLeft = 0;
  private trailer = false;

  constructor(
    private readonly onHead: (h: Head) => void,
    private readonly onBody: (b: Uint8Array) => void,
    private readonly onEnd: () => void,
    private readonly bodyless = false,
  ) {}

  push(d: Uint8Array): void {
    if (this.done) return;
    this.buf.push(d);
    if (!this.head && !this.readHead()) return;
    this.readBody();
  }

  eof(): void {
    if (this.done) return;
    if (this.head && this.left < 0 && !this.chunked) this.finish();
    else throw new Error('the connection closed before the response ended');
  }

  rest(): Uint8Array {
    return this.buf.takeAll();
  }

  private readHead(): boolean {
    const all = this.buf.peek();
    const end = indexOf(all, CRLF2);
    if (end < 0) {
      if (all.length > MAX_HEAD) throw new Error('response head too large');
      return false;
    }
    const head = parseHead(text(this.buf.take(end + 4).subarray(0, end)));
    this.head = head;
    this.chunked = /chunked/i.test(head.headers.get('transfer-encoding') ?? '');
    const cl = head.headers.get('content-length');
    this.left = cl !== undefined && !this.chunked ? Number(cl) : -1;
    this.onHead(head);
    if (this.bodyless || head.status === 204 || head.status === 304 || head.status === 101 || this.left === 0) this.finish();
    return !this.done;
  }

  private readBody(): void {
    while (!this.done && this.buf.length) {
      if (this.chunked) {
        if (!this.readChunk()) return;
      } else if (this.left >= 0) {
        const part = this.buf.take(Math.min(this.left, this.buf.length));
        this.left -= part.length;
        this.onBody(part);
        if (this.left === 0) this.finish();
      } else this.onBody(this.buf.takeAll());
    }
  }

  private readChunk(): boolean {
    if (this.trailer) {
      const all = this.buf.peek();
      const at = indexOf(all, utf8('\r\n'));
      if (at < 0) {
        if (all.length > MAX_LINE) throw new Error('trailer too long');
        return false;
      }
      const empty = at === 0;
      this.buf.take(at + 2);
      if (empty) this.finish();
      return true;
    }
    if (this.chunkLeft === 0) {
      const all = this.buf.peek();
      const at = indexOf(all, utf8('\r\n'));
      if (at < 0) {
        if (all.length > MAX_LINE) throw new Error('chunk header too long');
        return false;
      }
      const size = parseInt(text(all.subarray(0, at)).split(';')[0], 16);
      if (!Number.isFinite(size) || size < 0) throw new Error('bad chunk size');
      this.buf.take(at + 2);
      if (size === 0) this.trailer = true;
      else this.chunkLeft = size + 2;
      return true;
    }
    const part = this.buf.take(Math.min(this.chunkLeft, this.buf.length));
    this.chunkLeft -= part.length;
    const data = this.chunkLeft >= 2 ? part : part.subarray(0, Math.max(0, part.length - (2 - this.chunkLeft)));
    if (data.length) this.onBody(data);
    return true;
  }

  private finish(): void {
    this.done = true;
    this.onEnd();
  }
}

export function request(mux: Mux, method: string, path: string, headers: [string, string][] = [], body?: Uint8Array | string): Promise<Response> {
  return new Promise((resolve, reject) => {
    mux.open('daemon').then((s) => {
      const parts: Uint8Array[] = [];
      let settled = false;
      const fail = (e: unknown) => {
        if (settled) return;
        settled = true;
        s.close();
        reject(e instanceof Error ? e : new Error(String(e)));
      };
      const r = new HttpReader(
        () => {},
        (b) => parts.push(b),
        () => {
          if (settled) return;
          settled = true;
          s.close();
          resolve({ ...r.head!, body: concat(...parts) });
        },
      );
      s.onData = (d) => {
        try {
          r.push(d);
        } catch (e) {
          fail(e);
        }
      };
      s.onEof = () => {
        try {
          r.eof();
        } catch (e) {
          fail(e);
        }
      };
      s.onClose = () => {
        try {
          r.eof();
        } catch (e) {
          fail(e);
        }
      };
      s.write(encodeRequest(method, path, headers, body)).catch(fail);
    }, reject);
  });
}

export interface SseEvent {
  id?: string;
  event: string;
  data: string;
}

export class SseParser {
  private buf = '';
  private dec = new TextDecoder();
  private id: string | undefined;
  private event = '';
  private data: string[] = [];
  lastId: string | undefined;

  push(bytes: Uint8Array): SseEvent[] {
    this.buf += this.dec.decode(bytes, { stream: true });
    if (this.buf.length > MAX_EVENT) throw new Error('event too large');
    const out: SseEvent[] = [];
    let nl: number;
    while ((nl = this.buf.indexOf('\n')) >= 0) {
      const line = this.buf.slice(0, nl).replace(/\r$/, '');
      this.buf = this.buf.slice(nl + 1);
      const ev = this.line(line);
      if (ev) out.push(ev);
    }
    return out;
  }

  private line(line: string): SseEvent | null {
    if (!line) {
      if (!this.data.length) {
        this.event = '';
        return null;
      }
      const ev = { id: this.id, event: this.event, data: this.data.join('\n') };
      if (ev.id !== undefined) this.lastId = ev.id;
      this.id = undefined;
      this.event = '';
      this.data = [];
      return ev;
    }
    if (line.startsWith(':')) return null;
    const i = line.indexOf(':');
    const field = i < 0 ? line : line.slice(0, i);
    let value = i < 0 ? '' : line.slice(i + 1);
    if (value.startsWith(' ')) value = value.slice(1);
    if (field === 'data') this.data.push(value);
    else if (field === 'event') this.event = value;
    else if (field === 'id' && !value.includes('\0')) this.id = value;
    return null;
  }
}

export function envelope(ev: SseEvent): Record<string, unknown> | null {
  let v: unknown;
  try {
    v = JSON.parse(ev.data);
  } catch {
    return null;
  }
  if (!v || typeof v !== 'object' || Array.isArray(v)) return null;
  const o = v as Record<string, unknown>;
  if (!('type' in o) && ev.event) o.type = ev.event;
  if (!('id' in o) && ev.id !== undefined) o.id = ev.id;
  return o;
}

export interface Sse {
  close(): void;
}

export async function openSse(mux: Mux, lastId: string | undefined, onEvent: (e: Record<string, unknown>) => void, onEnd: (ok: boolean) => void, onOpen: () => void = () => {}, parser = new SseParser()): Promise<Sse> {
  const s = await mux.open('daemon');
  let got = false;
  let ended = false;
  const end = (ok: boolean) => {
    if (ended) return;
    ended = true;
    s.close();
    onEnd(ok && got);
  };
  const headers: [string, string][] = [['Accept', 'text/event-stream']];
  if (lastId) headers.push(['Last-Event-ID', lastId]);
  const r = new HttpReader(
    (h) => {
      if (h.status === 200) onOpen();
      else end(false);
    },
    (b) => {
      got = true;
      for (const ev of parser.push(b)) {
        const env = envelope(ev);
        if (env) onEvent(env);
      }
    },
    () => end(true),
  );
  const safe = (fn: () => void) => () => {
    try {
      fn();
    } catch {
      end(false);
    }
  };
  s.onData = (d) => safe(() => r.push(d))();
  s.onEof = safe(() => r.eof());
  s.onClose = () => end(true);
  await s.write(encodeRequest('GET', '/v1/events', headers));
  return { close: () => end(false) };
}
