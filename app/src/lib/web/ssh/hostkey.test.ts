import { describe, expect, it } from 'vitest';
import { HostKeyError, ecdsaRawFromSsh, ecdsaSshFromRaw, fingerprintOf, hostKeyInfo, parseHostKeyType, verifySignature, wrapSignature } from './hostkey';
import { makeHostKey, type HostKind } from './mock-server';
import { Writer, fromBase64, utf8 } from './wire';

const data = utf8('exchange hash');
const kinds: HostKind[] = ['ed25519', 'ecdsa', 'rsa-sha2-512', 'rsa-sha2-256'];

describe('host key signatures', () => {
  it.each(kinds)('verifies a valid %s signature', async (kind) => {
    const k = await makeHostKey(kind);
    const sig = wrapSignature(k.algorithm, await k.sign(data));
    expect(await verifySignature(k.algorithm, k.blob, sig, data)).toBe(true);
  });

  it.each(kinds)('rejects a %s signature over other data', async (kind) => {
    const k = await makeHostKey(kind);
    const sig = wrapSignature(k.algorithm, await k.sign(data));
    expect(await verifySignature(k.algorithm, k.blob, sig, utf8('other'))).toBe(false);
  });

  it.each(kinds)('rejects a %s signature made by another key', async (kind) => {
    const a = await makeHostKey(kind);
    const b = await makeHostKey(kind);
    const sig = wrapSignature(a.algorithm, await a.sign(data));
    expect(await verifySignature(a.algorithm, b.blob, sig, data)).toBe(false);
  });

  it('rejects a signature whose algorithm name differs from the negotiated one', async () => {
    const k = await makeHostKey('ed25519');
    const sig = wrapSignature('ssh-rsa', await k.sign(data));
    await expect(verifySignature('ssh-ed25519', k.blob, sig, data)).rejects.toThrow(HostKeyError);
  });

  it('rejects a host key blob of another type than the algorithm', async () => {
    const ed = await makeHostKey('ed25519');
    const ec = await makeHostKey('ecdsa');
    await expect(verifySignature('ssh-ed25519', ec.blob, wrapSignature('ssh-ed25519', await ed.sign(data)), data)).rejects.toThrow('does not match');
    await expect(verifySignature('ecdsa-sha2-nistp256', ed.blob, wrapSignature('ecdsa-sha2-nistp256', await ec.sign(data)), data)).rejects.toThrow('does not match');
    await expect(verifySignature('rsa-sha2-256', ed.blob, wrapSignature('rsa-sha2-256', new Uint8Array(256)), data)).rejects.toThrow('ssh-rsa');
  });

  it('rejects unknown algorithms, trailing bytes and malformed keys', async () => {
    const k = await makeHostKey('ed25519');
    await expect(verifySignature('ssh-dss', k.blob, wrapSignature('ssh-dss', new Uint8Array(40)), data)).rejects.toThrow('unsupported');
    const trailing = new Uint8Array([...wrapSignature('ssh-ed25519', await k.sign(data)), 0]);
    await expect(verifySignature('ssh-ed25519', k.blob, trailing, data)).rejects.toThrow('malformed host signature');
    const shortKey = new Writer().string('ssh-ed25519').string(new Uint8Array(5)).finish();
    await expect(verifySignature('ssh-ed25519', shortKey, wrapSignature('ssh-ed25519', new Uint8Array(64)), data)).rejects.toThrow('malformed ed25519');
    const badCurve = new Writer().string('ecdsa-sha2-nistp256').string('nistp384').string(new Uint8Array(65)).finish();
    await expect(verifySignature('ecdsa-sha2-nistp256', badCurve, wrapSignature('ecdsa-sha2-nistp256', new Uint8Array(8)), data)).rejects.toThrow('malformed ecdsa');
    const weakRsa = new Writer().string('ssh-rsa').mpint(Uint8Array.of(1, 0, 1)).mpint(new Uint8Array(32).fill(7)).finish();
    await expect(verifySignature('rsa-sha2-256', weakRsa, wrapSignature('rsa-sha2-256', new Uint8Array(32)), data)).rejects.toThrow('too short');
  });

  it('converts ecdsa signatures between raw and ssh form with padding and stripping', () => {
    const raw = new Uint8Array(64);
    raw[0] = 0x80;
    raw[31] = 1;
    raw[32] = 0;
    raw[63] = 2;
    const ssh = ecdsaSshFromRaw(raw);
    expect(Array.from(ecdsaRawFromSsh(ssh, 32))).toEqual(Array.from(raw));
    expect(() => ecdsaRawFromSsh(new Writer().mpint(new Uint8Array(33).fill(1)).mpint(Uint8Array.of(1)).finish(), 32)).toThrow('too large');
    expect(() => ecdsaRawFromSsh(new Uint8Array([...ssh, 0]), 32)).toThrow('malformed');
  });
});

describe('fingerprints', () => {
  it('matches ssh-keygen -l for a known key', async () => {
    const blob = fromBase64('AAAAC3NzaC1lZDI1NTE5AAAAIFy/h3v4h30xc0TGpLGIJ8NU+EXWJSVQNy2ruvEPrBc5');
    expect(await fingerprintOf(blob)).toBe('SHA256:p04pS6VPhDZGjIMWfOMnnK4g64aAvhLRYwC7kg9A7kw');
    expect(parseHostKeyType(blob)).toBe('ssh-ed25519');
    expect(await hostKeyInfo('ssh-ed25519', blob)).toEqual({ algorithm: 'ssh-ed25519', blob, fingerprint: 'SHA256:p04pS6VPhDZGjIMWfOMnnK4g64aAvhLRYwC7kg9A7kw' });
  });
});
