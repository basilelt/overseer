import { Buffered, concat, indexOf, text, utf8 } from './bytes';
import { MAX_HEAD, parseHead, type Head } from './http';
import type { Mux, MuxStream } from './mux';

export const MAX_FRAME = 16 * 1024 * 1024;

export const TEXT = 1;
export const BINARY = 2;
export const CLOSE_OP = 8;
export const PING_OP = 9;
export const PONG_OP = 10;

export function encodeFrame(op: number, payload: Uint8Array, mask: Uint8Array = crypto.getRandomValues(new Uint8Array(4))): Uint8Array {
  const n = payload.length;
  const lenBytes = n < 126 ? 0 : n < 65536 ? 2 : 8;
  const out = new Uint8Array(2 + lenBytes + 4 + n);
  const v = new DataView(out.buffer);
  out[0] = 0x80 | op;
  if (n < 126) out[1] = 0x80 | n;
  else if (n < 65536) {
    out[1] = 0x80 | 126;
    v.setUint16(2, n);
  } else {
    out[1] = 0x80 | 127;
    v.setBigUint64(2, BigInt(n));
  }
  const at = 2 + lenBytes;
  out.set(mask, at);
  for (let i = 0; i < n; i++) out[at + 4 + i] = payload[i] ^ mask[i & 3];
  return out;
}

export interface Frame {
  op: number;
  payload: Uint8Array;
}

export class FrameReader {
  private buf = new Buffered();
  private parts: Uint8Array[] = [];
  private firstOp = 0;
  private held = 0;

  constructor(private readonly fromClient = false) {}

  push(d: Uint8Array): Frame[] {
    this.buf.push(d);
    const out: Frame[] = [];
    for (;;) {
      if (this.buf.length < 2) return out;
      const h = this.buf.peek();
      const fin = (h[0] & 0x80) !== 0;
      const op = h[0] & 0x0f;
      if (!!(h[1] & 0x80) !== this.fromClient) throw new Error(this.fromClient ? 'unmasked frame from the client' : 'masked frame from the server');
      let len = h[1] & 0x7f;
      let at = 2;
      if (len === 126) {
        if (h.length < 4) return out;
        len = new DataView(h.buffer, h.byteOffset).getUint16(2);
        at = 4;
      } else if (len === 127) {
        if (h.length < 10) return out;
        const big = new DataView(h.buffer, h.byteOffset).getBigUint64(2);
        if (big > BigInt(MAX_FRAME)) throw new Error('websocket frame too large');
        len = Number(big);
        at = 10;
      }
      if (len > MAX_FRAME) throw new Error('websocket frame too large');
      const maskLen = this.fromClient ? 4 : 0;
      if (h.length < at + maskLen + len) return out;
      const raw = this.buf.take(at + maskLen + len);
      const payload = raw.slice(at + maskLen);
      if (this.fromClient) for (let i = 0; i < len; i++) payload[i] ^= raw[at + (i & 3)];
      if (op >= 8) {
        out.push({ op, payload });
        continue;
      }
      if (op !== 0) {
        this.firstOp = op;
        this.parts = [];
        this.held = 0;
      }
      this.parts.push(payload);
      this.held += payload.length;
      if (this.held > MAX_FRAME) throw new Error('websocket message too large');
      if (fin) {
        out.push({ op: this.firstOp, payload: this.parts.length === 1 ? payload : concat(...this.parts) });
        this.parts = [];
        this.held = 0;
      }
    }
  }

  rest(): Uint8Array {
    return this.buf.takeAll();
  }
}

export interface Ws {
  send(data: Uint8Array | string): void;
  close(): void;
}

export interface WsHandlers {
  onHead?(head: Head): void;
  onMessage(data: Uint8Array): void;
  onClose(): void;
}

export async function openWs(mux: Mux, path: string, h: WsHandlers): Promise<Ws> {
  const s: MuxStream = await mux.open('daemon');
  const key = btoa(String.fromCharCode(...crypto.getRandomValues(new Uint8Array(16))));
  const frames = new FrameReader();
  let open = false;
  let closed = false;
  const shut = () => {
    if (closed) return;
    closed = true;
    s.close();
    h.onClose();
  };
  const tail = new Buffered();
  const upgraded = new Promise<void>((resolve, reject) => {
    const feed = (d: Uint8Array) => {
      try {
        for (const f of frames.push(d)) {
          if (f.op === TEXT || f.op === BINARY) h.onMessage(f.payload);
          else if (f.op === PING_OP) void s.write(encodeFrame(PONG_OP, f.payload)).catch(() => {});
          else if (f.op === CLOSE_OP) return shut();
        }
      } catch {
        shut();
      }
    };
    s.onData = (d) => {
      if (open) return feed(d);
      tail.push(d);
      const all = tail.peek();
      const end = indexOf(all, utf8('\r\n\r\n'));
      if (end < 0) return all.length > MAX_HEAD ? reject(new Error('websocket handshake failed')) : undefined;
      let head: Head;
      try {
        head = parseHead(text(all.subarray(0, end)));
      } catch (e) {
        return reject(e);
      }
      if (head.status !== 101) {
        const body = text(all.subarray(end + 4));
        const msg = /"error"\s*:\s*"([^"]*)"/.exec(body)?.[1];
        return reject(new Error(msg ?? `websocket handshake failed: HTTP ${head.status}`));
      }
      open = true;
      h.onHead?.(head);
      const rest = tail.takeAll().subarray(end + 4);
      resolve();
      if (rest.length) feed(rest);
    };
    s.onEof = shut;
    s.onClose = () => {
      if (!open) reject(new Error('the connection closed'));
      shut();
    };
  });
  const req = `GET ${path} HTTP/1.1\r\nHost: localhost\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: ${key}\r\n\r\n`;
  try {
    await s.write(utf8(req));
    await upgraded;
  } catch (e) {
    s.close();
    throw e;
  }
  return {
    send: (data) => {
      if (closed) return;
      void s.write(typeof data === 'string' ? encodeFrame(TEXT, utf8(data)) : encodeFrame(BINARY, data)).catch(shut);
    },
    close: () => {
      if (closed) return;
      void s.write(encodeFrame(CLOSE_OP, new Uint8Array(0))).catch(() => {});
      shut();
    },
  };
}
