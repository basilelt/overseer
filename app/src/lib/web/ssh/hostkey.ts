import { Reader, Writer, stripLeadingZeros, toBase64 } from './wire';
import type { HostKeyInfo } from './types';

export const HOST_KEY_ALGORITHMS = ['ssh-ed25519', 'ecdsa-sha2-nistp256', 'rsa-sha2-512', 'rsa-sha2-256'];

export class HostKeyError extends Error {}

export function subtle(): SubtleCrypto {
  const s = globalThis.crypto?.subtle;
  if (!s) throw new Error('WebCrypto is not available in this context');
  return s;
}

export function bs(b: Uint8Array): BufferSource {
  return b as BufferSource;
}

export async function sha256(data: Uint8Array): Promise<Uint8Array> {
  return new Uint8Array(await subtle().digest('SHA-256', bs(data)));
}

export function base64NoPad(b: Uint8Array): string {
  return toBase64(b).replace(/=+$/, '');
}

export async function fingerprintOf(blob: Uint8Array): Promise<string> {
  return `SHA256:${base64NoPad(await sha256(blob))}`;
}

export async function hostKeyInfo(algorithm: string, blob: Uint8Array): Promise<HostKeyInfo> {
  return { algorithm, blob, fingerprint: await fingerprintOf(blob) };
}

export function ecdsaRawFromSsh(sigBlob: Uint8Array, size: number): Uint8Array {
  const r = new Reader(sigBlob);
  const parts = [r.mpint(), r.mpint()];
  if (r.remaining) throw new HostKeyError('malformed ecdsa signature');
  const out = new Uint8Array(size * 2);
  parts.forEach((p, i) => {
    if (p.length > size) throw new HostKeyError('ecdsa signature component too large');
    out.set(p, i * size + size - p.length);
  });
  return out;
}

export function ecdsaSshFromRaw(raw: Uint8Array): Uint8Array {
  const half = raw.length / 2;
  return new Writer().mpint(raw.subarray(0, half)).mpint(raw.subarray(half)).finish();
}

function b64url(b: Uint8Array): string {
  return toBase64(b).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}

export function parseHostKeyType(blob: Uint8Array): string {
  return new Reader(blob).text();
}

async function verifyEd25519(blob: Uint8Array, sig: Uint8Array, data: Uint8Array): Promise<boolean> {
  const r = new Reader(blob);
  r.string();
  const raw = r.string();
  if (raw.length !== 32 || r.remaining) throw new HostKeyError('malformed ed25519 host key');
  const key = await subtle().importKey('raw', bs(raw), 'Ed25519', false, ['verify']);
  return subtle().verify('Ed25519', key, bs(sig), bs(data));
}

async function verifyEcdsa(blob: Uint8Array, sig: Uint8Array, data: Uint8Array): Promise<boolean> {
  const r = new Reader(blob);
  r.string();
  const curve = r.text();
  const point = r.string();
  if (curve !== 'nistp256' || point.length !== 65 || point[0] !== 4 || r.remaining) {
    throw new HostKeyError('malformed ecdsa host key');
  }
  const key = await subtle().importKey('raw', bs(point), { name: 'ECDSA', namedCurve: 'P-256' }, false, ['verify']);
  return subtle().verify({ name: 'ECDSA', hash: 'SHA-256' }, key, bs(ecdsaRawFromSsh(sig, 32)), bs(data));
}

async function verifyRsa(hash: 'SHA-256' | 'SHA-512', blob: Uint8Array, sig: Uint8Array, data: Uint8Array): Promise<boolean> {
  const r = new Reader(blob);
  if (r.text() !== 'ssh-rsa') throw new HostKeyError('rsa signature needs an ssh-rsa host key');
  const e = r.mpint();
  const n = r.mpint();
  if (r.remaining || n.length < 256) throw new HostKeyError('malformed or too short rsa host key');
  const jwk = { kty: 'RSA', n: b64url(n), e: b64url(stripLeadingZeros(e)), ext: true };
  const key = await subtle().importKey('jwk', jwk, { name: 'RSASSA-PKCS1-v1_5', hash }, false, ['verify']);
  return subtle().verify('RSASSA-PKCS1-v1_5', key, bs(sig), bs(data));
}

export async function verifySignature(algorithm: string, blob: Uint8Array, signature: Uint8Array, data: Uint8Array): Promise<boolean> {
  const r = new Reader(signature);
  const sigAlg = r.text();
  const sig = r.string();
  if (r.remaining) throw new HostKeyError('malformed host signature');
  if (sigAlg !== algorithm) throw new HostKeyError(`host signature algorithm ${sigAlg} does not match ${algorithm}`);
  const keyType = parseHostKeyType(blob);
  switch (algorithm) {
    case 'ssh-ed25519':
      if (keyType !== algorithm) throw new HostKeyError('host key type does not match the negotiated algorithm');
      return verifyEd25519(blob, sig, data);
    case 'ecdsa-sha2-nistp256':
      if (keyType !== algorithm) throw new HostKeyError('host key type does not match the negotiated algorithm');
      return verifyEcdsa(blob, sig, data);
    case 'rsa-sha2-512':
      return verifyRsa('SHA-512', blob, sig, data);
    case 'rsa-sha2-256':
      return verifyRsa('SHA-256', blob, sig, data);
    default:
      throw new HostKeyError(`unsupported host key algorithm ${algorithm}`);
  }
}

export function wrapSignature(algorithm: string, sig: Uint8Array): Uint8Array {
  return new Writer().string(algorithm).string(sig).finish();
}
