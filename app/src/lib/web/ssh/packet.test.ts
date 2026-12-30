import { afterEach, describe, expect, it, vi } from 'vitest';
import { ByteQueue, GcmState, MAX_PACKET_LENGTH, Receiver, Sender, gcmState, paddingFor } from './packet';

const key = new Uint8Array(32).map((_, i) => i);
const iv = new Uint8Array(12).map((_, i) => 0x10 + i);

afterEach(() => vi.restoreAllMocks());

describe('ByteQueue', () => {
  it('peeks and takes across chunk boundaries', () => {
    const q = new ByteQueue();
    q.push(Uint8Array.of(1, 2));
    q.push(new Uint8Array());
    q.push(Uint8Array.of(3, 4, 5));
    expect(q.length).toBe(5);
    expect(Array.from(q.peek(4))).toEqual([1, 2, 3, 4]);
    expect(Array.from(q.take(3))).toEqual([1, 2, 3]);
    expect(Array.from(q.take(2))).toEqual([4, 5]);
    expect(q.length).toBe(0);
  });

  it('refuses to read more than is queued', () => {
    expect(() => new ByteQueue().peek(1)).toThrow(RangeError);
  });

  it('splits lines and reports an incomplete one', () => {
    const q = new ByteQueue();
    q.push(utf8('SSH-2'));
    expect(q.takeLine(100)).toBeNull();
    q.push(utf8('.0-x\r\nrest'));
    expect(new TextDecoder().decode(q.takeLine(100)!)).toBe('SSH-2.0-x\r\n');
    expect(q.length).toBe(4);
  });

  it('rejects a preamble that never ends', () => {
    const q = new ByteQueue();
    q.push(new Uint8Array(200).fill(65));
    expect(() => q.takeLine(100)).toThrow('line too long');
  });
});

function utf8(s: string): Uint8Array {
  return new TextEncoder().encode(s);
}

describe('padding', () => {
  it('pads to 8 in the clear and to 16 inside GCM with at least 4 bytes', () => {
    for (let n = 1; n < 80; n++) {
      const clear = paddingFor(n, false);
      expect((5 + n + clear) % 8).toBe(0);
      expect(clear).toBeGreaterThanOrEqual(4);
      const gcm = paddingFor(n, true);
      expect((1 + n + gcm) % 16).toBe(0);
      expect(gcm).toBeGreaterThanOrEqual(4);
    }
  });
});

describe('GcmState', () => {
  it('increments only the 8-byte invocation counter with carry', () => {
    const s = new GcmState({} as CryptoKey, Uint8Array.of(1, 2, 3, 4, 0, 0, 0, 0, 0xff, 0xff, 0xff, 0xff));
    s.advance();
    expect(Array.from(s.nonce())).toEqual([1, 2, 3, 4, 0, 0, 0, 1, 0, 0, 0, 0]);
    s.advance();
    expect(Array.from(s.nonce().subarray(8))).toEqual([0, 0, 0, 1]);
    expect(Array.from(s.nonce().subarray(0, 4))).toEqual([1, 2, 3, 4]);
  });

  it('wraps the counter at 2^64', () => {
    const s = new GcmState({} as CryptoKey, Uint8Array.of(9, 9, 9, 9, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff));
    s.advance();
    expect(Array.from(s.nonce().subarray(4))).toEqual([0, 0, 0, 0, 0, 0, 0, 0]);
  });
});

describe('packet codec', () => {
  it('round-trips unencrypted packets and increments sequence numbers', async () => {
    const s = new Sender();
    const r = new Receiver();
    const q = new ByteQueue();
    q.push(await s.encode(Uint8Array.of(1, 2, 3)));
    q.push(await s.encode(Uint8Array.of(4)));
    expect(Array.from((await r.next(q))!.payload)).toEqual([1, 2, 3]);
    const second = (await r.next(q))!;
    expect(Array.from(second.payload)).toEqual([4]);
    expect(second.seq).toBe(1);
    expect(s.seq).toBe(2);
    expect(await r.next(q)).toBeNull();
  });

  it('round-trips GCM packets and uses a fresh nonce for every packet', async () => {
    const s = new Sender();
    const r = new Receiver();
    s.install(await gcmState(key, iv), false);
    r.install(await gcmState(key, iv), false);
    const real = crypto.subtle.encrypt.bind(crypto.subtle);
    const nonces: string[] = [];
    vi.spyOn(crypto.subtle, 'encrypt').mockImplementation((alg, k, d) => {
      nonces.push(Array.from((alg as AesGcmParams).iv as Uint8Array).join(','));
      return real(alg, k, d);
    });
    const q = new ByteQueue();
    const payloads = [Uint8Array.of(94, 1), new Uint8Array(1000).fill(7), Uint8Array.of(2)];
    for (const p of payloads) q.push(await s.encode(p));
    expect(nonces).toHaveLength(3);
    expect(new Set(nonces).size).toBe(3);
    expect(nonces[1]).toBe('16,17,18,19,20,21,22,23,24,25,26,28');
    for (const p of payloads) expect(Array.from((await r.next(q))!.payload)).toEqual(Array.from(p));
  });

  it('binds the length field as additional authenticated data', async () => {
    const s = new Sender();
    s.install(await gcmState(key, iv), false);
    const encrypt = vi.spyOn(crypto.subtle, 'encrypt');
    const out = await s.encode(Uint8Array.of(1));
    const aad = (encrypt.mock.calls[0][0] as AesGcmParams).additionalData as Uint8Array;
    expect(Array.from(aad)).toEqual(Array.from(out.subarray(0, 4)));
    expect(out.length).toBe(4 + 16 + 16);
  });

  it('rejects a tampered length, ciphertext or tag', async () => {
    for (const idx of [3, 6, 100]) {
      const s = new Sender();
      const r = new Receiver();
      s.install(await gcmState(key, iv), false);
      r.install(await gcmState(key, iv), false);
      const pkt = await s.encode(new Uint8Array(100).fill(1));
      const bad = pkt.slice();
      bad[Math.min(idx, bad.length - 1)] ^= 1;
      const q = new ByteQueue();
      q.push(bad);
      await expect(r.next(q)).rejects.toThrow(/authentication failed|invalid packet length/);
    }
  });

  it('rejects a replayed packet because the nonce moved on', async () => {
    const s = new Sender();
    const r = new Receiver();
    s.install(await gcmState(key, iv), false);
    r.install(await gcmState(key, iv), false);
    const pkt = await s.encode(Uint8Array.of(1));
    const q = new ByteQueue();
    q.push(pkt);
    q.push(pkt);
    await r.next(q);
    await expect(r.next(q)).rejects.toThrow('authentication failed');
  });

  it('resets sequence numbers when strict kex installs keys', async () => {
    const s = new Sender();
    const r = new Receiver();
    const q = new ByteQueue();
    for (let i = 0; i < 3; i++) {
      q.push(await s.encode(Uint8Array.of(1)));
      await r.next(q);
    }
    expect([s.seq, r.seq]).toEqual([3, 3]);
    s.install(await gcmState(key, iv), true);
    r.install(await gcmState(key, iv), true);
    expect([s.seq, r.seq]).toEqual([0, 0]);
    s.install(await gcmState(key, iv), false);
    await s.encode(Uint8Array.of(1));
    s.install(await gcmState(key, iv), false);
    expect(s.seq).toBe(1);
  });

  it('wraps sequence numbers at 2^32', async () => {
    const s = new Sender();
    s.seq = 0xffffffff;
    await s.encode(Uint8Array.of(1));
    expect(s.seq).toBe(0);
  });

  it('waits for the rest of a packet that arrived in pieces', async () => {
    const s = new Sender();
    const r = new Receiver();
    const pkt = await s.encode(new Uint8Array(50).fill(3));
    const q = new ByteQueue();
    q.push(pkt.subarray(0, 2));
    expect(await r.next(q)).toBeNull();
    q.push(pkt.subarray(2, 20));
    expect(await r.next(q)).toBeNull();
    q.push(pkt.subarray(20));
    expect((await r.next(q))!.payload).toHaveLength(50);
  });

  it.each([
    ['oversized', MAX_PACKET_LENGTH + 16],
    ['absurd', 0xffffffff],
    ['too small', 8],
    ['misaligned', 21],
  ])('rejects an %s packet length', async (_n, len) => {
    const q = new ByteQueue();
    const h = new Uint8Array(4);
    new DataView(h.buffer).setUint32(0, len);
    q.push(h);
    await expect(new Receiver().next(q)).rejects.toThrow('invalid packet length');
  });

  it('rejects a packet whose padding is shorter than 4 or longer than the body', async () => {
    for (const pad of [3, 200]) {
      const body = new Uint8Array(12);
      body[0] = pad;
      const q = new ByteQueue();
      const pkt = new Uint8Array(16);
      new DataView(pkt.buffer).setUint32(0, 12);
      pkt.set(body, 4);
      q.push(pkt);
      await expect(new Receiver().next(q)).rejects.toThrow('invalid padding');
    }
  });
});
