import { SshError } from './errors';
import { MSG } from './kex';
import type { SshChannel } from './types';
import { Writer } from './wire';

export const INITIAL_WINDOW = 2 * 1024 * 1024;
export const MAX_PACKET = 32768;

export interface ChannelHost {
  send(payload: Uint8Array): Promise<void>;
  release(localId: number): void;
}

export class Channel implements SshChannel {
  remoteId = -1;
  sendWindow = 0;
  peerMaxPacket = 0;
  recvWindow = INITIAL_WINDOW;
  exitStatus: number | undefined;

  private consumed = 0;
  private eofSent = false;
  private closeSent = false;
  private closed = false;
  private eofSeen = false;
  private closeReported = false;
  private writeChain: Promise<void> = Promise.resolve();
  private windowWaiters: (() => void)[] = [];
  private bufferedData: Uint8Array[] = [];
  private bufferedStderr: Uint8Array[] = [];
  private dataHandler: ((d: Uint8Array) => void) | null = null;
  private stderrHandler: ((d: Uint8Array) => void) | null = null;
  private eofHandler: (() => void) | null = null;
  private closeHandler: ((s?: number) => void) | null = null;

  constructor(
    readonly localId: number,
    private readonly host: ChannelHost,
  ) {}

  get onData(): ((d: Uint8Array) => void) | null {
    return this.dataHandler;
  }

  set onData(fn: ((d: Uint8Array) => void) | null) {
    this.dataHandler = fn;
    if (fn) for (const d of this.bufferedData.splice(0)) fn(d);
  }

  get onStderr(): ((d: Uint8Array) => void) | null {
    return this.stderrHandler;
  }

  set onStderr(fn: ((d: Uint8Array) => void) | null) {
    this.stderrHandler = fn;
    if (fn) for (const d of this.bufferedStderr.splice(0)) fn(d);
  }

  get onEof(): (() => void) | null {
    return this.eofHandler;
  }

  set onEof(fn: (() => void) | null) {
    this.eofHandler = fn;
    if (fn && this.eofSeen && !this.bufferedData.length) fn();
  }

  get onClose(): ((s?: number) => void) | null {
    return this.closeHandler;
  }

  set onClose(fn: ((s?: number) => void) | null) {
    this.closeHandler = fn;
    if (fn && this.closed && this.closeReported) fn(this.exitStatus);
  }

  open(remoteId: number, window: number, maxPacket: number): void {
    this.remoteId = remoteId;
    this.sendWindow = window;
    this.peerMaxPacket = maxPacket;
  }

  write(data: Uint8Array): Promise<void> {
    const p = this.writeChain.then(() => this.sendAll(data));
    this.writeChain = p.catch(() => {});
    return p;
  }

  private async sendAll(data: Uint8Array): Promise<void> {
    let off = 0;
    while (off < data.length) {
      if (this.closed || this.closeSent || this.eofSent) throw new SshError('channel', 'channel closed');
      const n = Math.min(data.length - off, this.sendWindow, this.peerMaxPacket, MAX_PACKET);
      if (n <= 0) {
        await new Promise<void>((res) => this.windowWaiters.push(res));
        continue;
      }
      this.sendWindow -= n;
      const pkt = new Writer(n + 16).u8(MSG.CHANNEL_DATA).u32(this.remoteId).string(data.subarray(off, off + n)).finish();
      off += n;
      await this.host.send(pkt);
    }
  }

  sendEof(): void {
    if (this.eofSent || this.closeSent || this.closed) return;
    this.eofSent = true;
    this.writeChain = this.writeChain.then(() => this.host.send(new Writer().u8(MSG.CHANNEL_EOF).u32(this.remoteId).finish())).catch(() => {});
  }

  close(): void {
    if (this.closeSent) return;
    this.closeSent = true;
    this.wake();
    this.host.send(new Writer().u8(MSG.CHANNEL_CLOSE).u32(this.remoteId).finish()).catch(() => {});
  }

  private wake(): void {
    for (const w of this.windowWaiters.splice(0)) w();
  }

  adjust(bytes: number): void {
    this.sendWindow = Math.min(this.sendWindow + bytes, 0xffffffff);
    this.wake();
  }

  receive(data: Uint8Array, stderr: boolean): void {
    if (this.closeSent || this.closed) return;
    if (data.length > this.recvWindow) throw new SshError('protocol', 'channel data exceeds the window');
    this.recvWindow -= data.length;
    const handler = stderr ? this.stderrHandler : this.dataHandler;
    if (handler) handler(data);
    else (stderr ? this.bufferedStderr : this.bufferedData).push(data.slice());
    this.consumed += data.length;
    if (this.consumed >= INITIAL_WINDOW / 2) {
      const grant = this.consumed;
      this.consumed = 0;
      this.recvWindow += grant;
      this.host.send(new Writer().u8(MSG.CHANNEL_WINDOW_ADJUST).u32(this.remoteId).u32(grant).finish()).catch(() => {});
    }
  }

  receiveEof(): void {
    this.eofSeen = true;
    this.eofHandler?.();
  }

  remoteClosed(): void {
    if (!this.closeSent) {
      this.closeSent = true;
      this.host.send(new Writer().u8(MSG.CHANNEL_CLOSE).u32(this.remoteId).finish()).catch(() => {});
    }
    this.terminate();
    this.host.release(this.localId);
  }

  terminate(): void {
    if (this.closed) return;
    this.closed = true;
    this.wake();
    this.closeReported = true;
    this.closeHandler?.(this.exitStatus);
  }
}
