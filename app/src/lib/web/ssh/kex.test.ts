import { afterEach, describe, expect, it, vi } from 'vitest';
import { CIPHER, KEX_ALGORITHM, MSG, STRICT_CLIENT, STRICT_SERVER, buildKexInit, deriveKeys, exchangeHash, negotiate, newEphemeral, parseKexInit, sharedSecret, type KexInit } from './kex';

afterEach(() => vi.restoreAllMocks());

function server(over: Partial<KexInit> = {}): KexInit {
  return {
    cookie: new Uint8Array(16),
    kex: [KEX_ALGORITHM],
    hostKey: ['rsa-sha2-256', 'ssh-ed25519'],
    encC2S: [CIPHER],
    encS2C: [CIPHER],
    macC2S: [],
    macS2C: [],
    compC2S: ['none'],
    compS2C: ['none'],
    firstFollows: false,
    ...over,
  };
}

describe('KEXINIT', () => {
  it('advertises ext-info and strict kex on the first exchange only', () => {
    const first = parseKexInit(buildKexInit(true));
    expect(first.kex).toEqual([KEX_ALGORITHM, 'ext-info-c', STRICT_CLIENT]);
    expect(first.hostKey).toEqual(['ssh-ed25519', 'ecdsa-sha2-nistp256', 'rsa-sha2-512', 'rsa-sha2-256']);
    expect(first.encC2S).toEqual([CIPHER]);
    expect(first.compS2C).toEqual(['none']);
    expect(parseKexInit(buildKexInit(false)).kex).toEqual([KEX_ALGORITHM]);
  });

  it('refuses to parse another message or a truncated list', () => {
    expect(() => parseKexInit(Uint8Array.of(MSG.NEWKEYS))).toThrow('not a KEXINIT');
    expect(() => parseKexInit(buildKexInit(true).subarray(0, 40))).toThrow('truncated');
  });
});

describe('negotiate', () => {
  it('picks the client preferred host key algorithm the server has', () => {
    expect(negotiate(server()).hostKeyAlgorithm).toBe('ssh-ed25519');
    expect(negotiate(server({ hostKey: ['rsa-sha2-256', 'rsa-sha2-512'] })).hostKeyAlgorithm).toBe('rsa-sha2-512');
  });

  it('detects strict kex support', () => {
    expect(negotiate(server()).strict).toBe(false);
    expect(negotiate(server({ kex: [KEX_ALGORITHM, STRICT_SERVER] })).strict).toBe(true);
  });

  it.each([
    ['kex', { kex: ['diffie-hellman-group14-sha1'] }, 'key exchange'],
    ['host key', { hostKey: ['ssh-dss'] }, 'host key algorithm'],
    ['cipher', { encS2C: ['aes128-ctr'] }, 'cipher'],
    ['compression', { compC2S: ['zlib'] }, 'compression'],
  ])('names what is missing when the server lacks a %s', (_n, over, what) => {
    expect(() => negotiate(server(over))).toThrow(what);
  });

  it('asks to discard a wrong first-packet guess only', () => {
    expect(negotiate(server({ firstFollows: true, kex: ['other', KEX_ALGORITHM] })).skipGuess).toBe(true);
    expect(negotiate(server({ firstFollows: true, hostKey: ['ssh-ed25519'] })).skipGuess).toBe(false);
    expect(negotiate(server({ firstFollows: false, kex: ['other', KEX_ALGORITHM] })).skipGuess).toBe(false);
  });
});

describe('key exchange primitives', () => {
  it('derives the same secret on both sides', async () => {
    const a = await newEphemeral();
    const b = await newEphemeral();
    expect(a.publicRaw).toHaveLength(32);
    expect(Array.from(await sharedSecret(a.privateKey, b.publicRaw))).toEqual(Array.from(await sharedSecret(b.privateKey, a.publicRaw)));
  });

  it('rejects a bad or low-order server key', async () => {
    const a = await newEphemeral();
    await expect(sharedSecret(a.privateKey, new Uint8Array(31))).rejects.toThrow('invalid server ephemeral key');
    await expect(sharedSecret(a.privateKey, new Uint8Array(32))).rejects.toThrow('invalid server ephemeral key');
  });

  it('explains when the runtime lacks X25519', async () => {
    vi.spyOn(crypto.subtle, 'generateKey').mockRejectedValue(new Error('x'));
    await expect(newEphemeral()).rejects.toThrow('does not support X25519');
  });

  it('hashes every input and derives four distinct keys', async () => {
    const base = {
      clientId: 'c',
      serverId: 's',
      clientKexInit: Uint8Array.of(1),
      serverKexInit: Uint8Array.of(2),
      hostKeyBlob: Uint8Array.of(3),
      clientPublic: Uint8Array.of(4),
      serverPublic: Uint8Array.of(5),
      secret: Uint8Array.of(0x80, 1),
    };
    const h = await exchangeHash(base);
    expect(h).toHaveLength(32);
    expect(Array.from(await exchangeHash({ ...base }))).toEqual(Array.from(h));
    for (const k of Object.keys(base) as (keyof typeof base)[]) {
      const v = base[k];
      const changed = typeof v === 'string' ? `${v}x` : Uint8Array.of(...v, 9);
      expect(Array.from(await exchangeHash({ ...base, [k]: changed }))).not.toEqual(Array.from(h));
    }
    const d = await deriveKeys(base.secret, h, h);
    const all = [d.ivC2S, d.ivS2C, d.keyC2S, d.keyS2C].map((x) => Array.from(x).join(','));
    expect(new Set(all).size).toBe(4);
  });
});
