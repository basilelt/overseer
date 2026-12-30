import { Buffered } from './bytes';

export const OPEN = 1;
export const OPEN_OK = 2;
export const OPEN_ERR = 3;
export const DATA = 4;
export const WINDOW = 5;
export const EOF = 6;
export const CLOSE = 7;
export const PING = 8;
export const PONG = 9;

export const INITIAL_WINDOW = 262_144;
export const MAX_DATA = 32_768;
export const MAX_PAYLOAD = 65_536;
export const PING_MS = 15_000;
export const MISSED_PONGS = 2;
const WINDOW_STEP = 32_768;

export class MuxOpenError extends Error {}

export interface ByteChannel {
  write(data: Uint8Array): Promise<void>;
  onData: ((d: Uint8Array) => void) | null;
  onClose: ((reason?: unknown) => void) | null;
  close(): void;
}

export function encode(kind: number, id: number, payload: Uint8Array = new Uint8Array(0)): Uint8Array {
  const out = new Uint8Array(9 + payload.length);
  const v = new DataView(out.buffer);
  out[0] = kind;
  v.setUint32(1, id);
  v.setUint32(5, payload.length);
  out.set(payload, 9);
  return out;
}

export class MuxStream {
  onData: ((d: Uint8Array) => void) | null = null;
  onEof: (() => void) | null = null;
  onClose: (() => void) | null = null;
  credit = INITIAL_WINDOW;
  consumed = 0;
  open = true;
  private waiting: (() => void)[] = [];

  constructor(
    readonly id: number,
    private readonly mux: Mux,
  ) {}

  async write(data: Uint8Array): Promise<void> {
    for (let at = 0; at < data.length; ) {
      while (this.open && this.credit <= 0) await new Promise<void>((r) => this.waiting.push(r));
      if (!this.open) throw new Error('stream closed');
      const n = Math.min(MAX_DATA, data.length - at, this.credit);
      this.credit -= n;
      await this.mux.send(encode(DATA, this.id, data.subarray(at, at + n)));
      at += n;
    }
  }

  grant(n: number): void {
    this.credit += n;
    this.wake();
  }

  sendEof(): void {
    if (this.open) void this.mux.send(encode(EOF, this.id)).catch(() => {});
  }

  close(): void {
    if (!this.open) return;
    void this.mux.send(encode(CLOSE, this.id)).catch(() => {});
    this.end();
  }

  end(): void {
    if (!this.open) return;
    this.open = false;
    this.wake();
    this.mux.forget(this.id);
    this.onClose?.();
  }

  delivered(n: number): void {
    this.consumed += n;
    if (this.consumed >= WINDOW_STEP) this.flushWindow();
  }

  flushWindow(): void {
    if (!this.consumed || !this.open) return;
    const v = new Uint8Array(4);
    new DataView(v.buffer).setUint32(0, this.consumed);
    this.consumed = 0;
    void this.mux.send(encode(WINDOW, this.id, v)).catch(() => {});
  }

  private wake(): void {
    const w = this.waiting;
    this.waiting = [];
    for (const r of w) r();
  }
}

interface Opening {
  stream: MuxStream;
  resolve: (s: MuxStream) => void;
  reject: (e: Error) => void;
}

export class Mux {
  private streams = new Map<number, MuxStream>();
  private opening = new Map<number, Opening>();
  private input = new Buffered();
  private next = 1;
  private tail: Promise<void> = Promise.resolve();
  private missed = 0;
  private timer: ReturnType<typeof setInterval> | undefined;
  private awaitingPong = false;
  closed = false;
  onDead: ((reason: string) => void) | null = null;
  onPong: (() => void) | null = null;

  constructor(
    private readonly ch: ByteChannel,
    leftover: Uint8Array = new Uint8Array(0),
    private readonly visible: () => boolean = () => true,
  ) {
    ch.onData = (d) => this.feed(d);
    ch.onClose = () => this.die('the connection closed');
    this.timer = setInterval(() => this.tick(), PING_MS);
    if (leftover.length) this.feed(leftover);
  }

  send(frame: Uint8Array): Promise<void> {
    if (this.closed) return Promise.reject(new Error('the connection closed'));
    const next = this.tail.then(() => this.ch.write(frame));
    this.tail = next.catch(() => {});
    return next;
  }

  open(target: string): Promise<MuxStream> {
    if (this.closed) return Promise.reject(new Error('the connection closed'));
    const id = this.next++;
    const stream = new MuxStream(id, this);
    return new Promise((resolve, reject) => {
      this.opening.set(id, { stream, resolve, reject });
      this.send(encode(OPEN, id, new TextEncoder().encode(target))).catch((e) => {
        this.opening.delete(id);
        reject(e);
      });
    });
  }

  forget(id: number): void {
    this.streams.delete(id);
  }

  ping(): void {
    this.awaitingPong = true;
    void this.send(encode(PING, 0, new Uint8Array(8))).catch(() => {});
  }

  close(): void {
    this.die('closed');
    this.ch.close();
  }

  private tick(): void {
    if (this.closed || !this.visible()) return;
    if (this.awaitingPong && ++this.missed >= MISSED_PONGS) return this.die('the server stopped answering');
    this.ping();
  }

  private feed(d: Uint8Array): void {
    this.input.push(d);
    for (;;) {
      if (this.input.length < 9) return;
      const head = this.input.peek();
      const v = new DataView(head.buffer, head.byteOffset, 9);
      const len = v.getUint32(5);
      if (len > MAX_PAYLOAD) return this.die(`mux frame of ${len} bytes`);
      if (this.input.length < 9 + len) return;
      const frame = this.input.take(9 + len);
      this.dispatch(frame[0], v.getUint32(1), frame.slice(9));
    }
  }

  private dispatch(kind: number, id: number, payload: Uint8Array): void {
    if (kind === PING) return void this.send(encode(PONG, 0, payload)).catch(() => {});
    if (kind === PONG) {
      this.awaitingPong = false;
      this.missed = 0;
      return this.onPong?.();
    }
    const opening = this.opening.get(id);
    if (opening) {
      if (kind === OPEN_OK) {
        this.opening.delete(id);
        this.streams.set(id, opening.stream);
        opening.resolve(opening.stream);
      } else if (kind === OPEN_ERR) {
        this.opening.delete(id);
        opening.reject(new MuxOpenError(new TextDecoder().decode(payload)));
      }
      return;
    }
    const s = this.streams.get(id);
    if (!s) return;
    if (kind === DATA) {
      s.onData?.(payload);
      s.delivered(payload.length);
    } else if (kind === WINDOW && payload.length === 4) s.grant(new DataView(payload.buffer, payload.byteOffset).getUint32(0));
    else if (kind === EOF) {
      s.flushWindow();
      s.onEof?.();
    } else if (kind === CLOSE) s.end();
  }

  private die(reason: string): void {
    if (this.closed) return;
    this.closed = true;
    clearInterval(this.timer);
    for (const o of this.opening.values()) o.reject(new Error(reason));
    this.opening.clear();
    for (const s of [...this.streams.values()]) s.end();
    this.streams.clear();
    this.onDead?.(reason);
  }
}

export const BANNER = 'SB:MUX 1\n';
