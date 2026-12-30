import { Channel, INITIAL_WINDOW, MAX_PACKET, type ChannelHost } from './channel';
import { SshError } from './errors';
import { MSG } from './kex';
import type { Transport } from './transport';
import type { SshChannel, SshSession } from './types';
import { Reader, Writer } from './wire';

interface PendingOpen {
  channel: Channel;
  res: () => void;
  rej: (e: Error) => void;
}

export class Connection implements SshSession, ChannelHost {
  onClose: ((reason?: string) => void) | null = null;

  private readonly channels = new Map<number, Channel>();
  private readonly opens = new Map<number, PendingOpen>();
  private readonly requestReplies = new Map<number, { res: () => void; rej: (e: Error) => void }>();
  private nextId = 0;
  private done = false;
  private keepAlive: ReturnType<typeof setInterval> | null = null;
  private keepAliveOutstanding = false;

  constructor(
    private readonly t: Transport,
    keepAliveMs?: number,
  ) {
    t.onMessage = (payload, seq) => this.handle(payload, seq);
    t.onClose = (reason) => this.terminate(reason);
    if (keepAliveMs && keepAliveMs > 0) this.keepAlive = setInterval(() => this.ping(), keepAliveMs);
  }

  send(payload: Uint8Array): Promise<void> {
    return this.t.send(payload);
  }

  release(localId: number): void {
    this.channels.delete(localId);
  }

  close(): void {
    this.t.close();
  }

  private ping(): void {
    if (this.keepAliveOutstanding) {
      this.t.disconnect(2, 'keepalive timeout', 'keepalive timeout');
      return;
    }
    this.keepAliveOutstanding = true;
    this.t.send(new Writer().u8(MSG.GLOBAL_REQUEST).string('keepalive@openssh.com').bool(true).finish()).catch(() => {});
  }

  private terminate(reason: string): void {
    if (this.done) return;
    this.done = true;
    if (this.keepAlive) clearInterval(this.keepAlive);
    const err = new SshError('closed', reason);
    for (const o of this.opens.values()) o.rej(err);
    this.opens.clear();
    for (const r of this.requestReplies.values()) r.rej(err);
    this.requestReplies.clear();
    for (const c of [...this.channels.values()]) c.terminate();
    this.channels.clear();
    this.onClose?.(reason);
  }

  async exec(command: string): Promise<SshChannel> {
    if (this.done) throw new SshError('closed', 'connection closed');
    const id = this.nextId++;
    const channel = new Channel(id, this);
    this.channels.set(id, channel);
    const opened = new Promise<void>((res, rej) => this.opens.set(id, { channel, res, rej }));
    opened.catch(() => {});
    await this.t.send(new Writer().u8(MSG.CHANNEL_OPEN).string('session').u32(id).u32(INITIAL_WINDOW).u32(MAX_PACKET).finish());
    try {
      await opened;
      const reply = new Promise<void>((res, rej) => this.requestReplies.set(id, { res, rej }));
      reply.catch(() => {});
      await this.t.send(new Writer().u8(MSG.CHANNEL_REQUEST).u32(channel.remoteId).string('exec').bool(true).string(command).finish());
      await reply;
    } catch (e) {
      this.channels.delete(id);
      this.opens.delete(id);
      this.requestReplies.delete(id);
      if (!this.done && channel.remoteId >= 0) channel.close();
      throw e;
    }
    return channel;
  }

  private reply(type: number, ...u32s: number[]): void {
    const w = new Writer().u8(type);
    for (const n of u32s) w.u32(n);
    this.t.send(w.finish()).catch(() => {});
  }

  private handle(payload: Uint8Array, seq: number): void {
    const r = new Reader(payload.subarray(1));
    switch (payload[0]) {
      case MSG.GLOBAL_REQUEST: {
        r.string();
        if (r.bool()) this.reply(MSG.REQUEST_FAILURE);
        return;
      }
      case MSG.REQUEST_SUCCESS:
      case MSG.REQUEST_FAILURE:
        this.keepAliveOutstanding = false;
        return;
      case MSG.CHANNEL_OPEN: {
        r.string();
        const sender = r.u32();
        this.t.send(new Writer().u8(MSG.CHANNEL_OPEN_FAILURE).u32(sender).u32(3).string('administratively prohibited').string('').finish()).catch(() => {});
        return;
      }
      case MSG.CHANNEL_OPEN_CONFIRMATION: {
        const id = r.u32();
        const pending = this.opens.get(id);
        if (!pending) return;
        this.opens.delete(id);
        pending.channel.open(r.u32(), r.u32(), r.u32());
        pending.res();
        return;
      }
      case MSG.CHANNEL_OPEN_FAILURE: {
        const id = r.u32();
        const pending = this.opens.get(id);
        if (!pending) return;
        this.opens.delete(id);
        this.channels.delete(id);
        const reason = r.u32();
        pending.rej(new SshError('channel', `the server refused to open a session channel (${r.text() || `reason ${reason}`})`));
        return;
      }
      case MSG.CHANNEL_SUCCESS:
      case MSG.CHANNEL_FAILURE: {
        const id = r.u32();
        const pending = this.requestReplies.get(id);
        if (!pending) return;
        this.requestReplies.delete(id);
        if (payload[0] === MSG.CHANNEL_SUCCESS) pending.res();
        else pending.rej(new SshError('channel', 'the server refused to run the command'));
        return;
      }
      case MSG.CHANNEL_WINDOW_ADJUST:
        this.channels.get(r.u32())?.adjust(r.u32());
        return;
      case MSG.CHANNEL_DATA:
        this.channels.get(r.u32())?.receive(r.string(), false);
        return;
      case MSG.CHANNEL_EXTENDED_DATA: {
        const ch = this.channels.get(r.u32());
        const type = r.u32();
        const data = r.string();
        if (ch && type === 1) ch.receive(data, true);
        return;
      }
      case MSG.CHANNEL_EOF:
        this.channels.get(r.u32())?.receiveEof();
        return;
      case MSG.CHANNEL_CLOSE:
        this.channels.get(r.u32())?.remoteClosed();
        return;
      case MSG.CHANNEL_REQUEST: {
        const ch = this.channels.get(r.u32());
        const name = r.text();
        const wantReply = r.bool();
        if (ch && name === 'exit-status') ch.exitStatus = r.u32();
        if (wantReply && ch) this.reply(MSG.CHANNEL_FAILURE, ch.remoteId);
        return;
      }
      default:
        this.reply(MSG.UNIMPLEMENTED, seq);
    }
  }
}
