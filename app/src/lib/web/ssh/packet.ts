import { bs, subtle } from './hostkey';
import { SshError } from './errors';

export const MAX_PACKET_LENGTH = 262144;
export const GCM_TAG = 16;
const GCM_BLOCK = 16;
const PLAIN_BLOCK = 8;

export class ByteQueue {
  private chunks: Uint8Array[] = [];
  private total = 0;

  get length(): number {
    return this.total;
  }

  push(chunk: Uint8Array): void {
    if (chunk.length === 0) return;
    this.chunks.push(chunk);
    this.total += chunk.length;
  }

  peek(n: number): Uint8Array {
    if (n > this.total) throw new RangeError('not enough bytes queued');
    if (this.chunks[0] && this.chunks[0].length >= n) return this.chunks[0].subarray(0, n);
    const out = new Uint8Array(n);
    let o = 0;
    for (const c of this.chunks) {
      const take = Math.min(c.length, n - o);
      out.set(c.subarray(0, take), o);
      o += take;
      if (o === n) break;
    }
    return out;
  }

  take(n: number): Uint8Array {
    const out = this.peek(n);
    let left = n;
    while (left > 0) {
      const c = this.chunks[0];
      if (c.length <= left) {
        left -= c.length;
        this.chunks.shift();
      } else {
        this.chunks[0] = c.subarray(left);
        left = 0;
      }
    }
    this.total -= n;
    return out;
  }

  takeLine(max: number): Uint8Array | null {
    let seen = 0;
    for (let ci = 0; ci < this.chunks.length; ci++) {
      const c = this.chunks[ci];
      const i = c.indexOf(10);
      if (i >= 0) return this.take(seen + i + 1);
      seen += c.length;
      if (seen > max) throw new SshError('protocol', 'line too long before the server identification');
    }
    return null;
  }
}

export class GcmState {
  private readonly view: DataView;

  constructor(
    readonly key: CryptoKey,
    private readonly iv: Uint8Array,
  ) {
    this.view = new DataView(iv.buffer, iv.byteOffset, iv.byteLength);
  }

  nonce(): Uint8Array {
    return this.iv;
  }

  advance(): void {
    const lo = (this.view.getUint32(8) + 1) >>> 0;
    this.view.setUint32(8, lo);
    if (lo === 0) this.view.setUint32(4, (this.view.getUint32(4) + 1) >>> 0);
  }
}

export async function gcmState(key: Uint8Array, iv: Uint8Array): Promise<GcmState> {
  const k = await subtle().importKey('raw', bs(key), 'AES-GCM', false, ['encrypt', 'decrypt']);
  return new GcmState(k, iv.slice(0, 12));
}

export function paddingFor(payloadLength: number, encrypted: boolean): number {
  const block = encrypted ? GCM_BLOCK : PLAIN_BLOCK;
  const unpadded = (encrypted ? 1 : 5) + payloadLength;
  let pad = block - (unpadded % block);
  if (pad < 4) pad += block;
  return pad;
}

export class Sender {
  seq = 0;
  private gcm: GcmState | null = null;

  get encrypted(): boolean {
    return this.gcm !== null;
  }

  install(state: GcmState, resetSeq: boolean): void {
    this.gcm = state;
    if (resetSeq) this.seq = 0;
  }

  async encode(payload: Uint8Array): Promise<Uint8Array> {
    const gcm = this.gcm;
    const pad = paddingFor(payload.length, gcm !== null);
    const packetLength = 1 + payload.length + pad;
    const out = new Uint8Array(4 + packetLength + (gcm ? GCM_TAG : 0));
    new DataView(out.buffer).setUint32(0, packetLength);
    out[4] = pad;
    out.set(payload, 5);
    crypto.getRandomValues(out.subarray(5 + payload.length, 4 + packetLength));
    this.seq = (this.seq + 1) >>> 0;
    if (!gcm) return out;
    const sealed = subtle().encrypt(
      { name: 'AES-GCM', iv: bs(gcm.nonce()), additionalData: bs(out.subarray(0, 4)), tagLength: GCM_TAG * 8 },
      gcm.key,
      bs(out.subarray(4, 4 + packetLength)),
    );
    gcm.advance();
    out.set(new Uint8Array(await sealed), 4);
    return out;
  }
}

export interface Packet {
  payload: Uint8Array;
  seq: number;
}

export class Receiver {
  seq = 0;
  private gcm: GcmState | null = null;

  install(state: GcmState, resetSeq: boolean): void {
    this.gcm = state;
    if (resetSeq) this.seq = 0;
  }

  async next(q: ByteQueue): Promise<Packet | null> {
    if (q.length < 4) return null;
    const gcm = this.gcm;
    const header = q.peek(4);
    const len = new DataView(header.buffer, header.byteOffset, 4).getUint32(0);
    const misaligned = gcm ? len % GCM_BLOCK !== 0 : (len + 4) % PLAIN_BLOCK !== 0;
    if (len > MAX_PACKET_LENGTH || len < (gcm ? 16 : 12) || misaligned) {
      throw new SshError('protocol', `invalid packet length ${len}`);
    }
    const total = 4 + len + (gcm ? GCM_TAG : 0);
    if (q.length < total) return null;
    const raw = q.take(total);
    let body: Uint8Array;
    if (gcm) {
      const aad = raw.slice(0, 4);
      try {
        const plain = await subtle().decrypt(
          { name: 'AES-GCM', iv: bs(gcm.nonce()), additionalData: bs(aad), tagLength: GCM_TAG * 8 },
          gcm.key,
          bs(raw.subarray(4)),
        );
        body = new Uint8Array(plain);
      } catch {
        throw new SshError('protocol', 'packet authentication failed');
      }
      gcm.advance();
    } else {
      body = raw.subarray(4);
    }
    const pad = body[0];
    if (pad < 4 || pad > body.length - 1) throw new SshError('protocol', 'invalid padding length');
    const seq = this.seq;
    this.seq = (this.seq + 1) >>> 0;
    return { payload: body.subarray(1, body.length - pad), seq };
  }
}
