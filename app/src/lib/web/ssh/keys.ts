import { bs, fingerprintOf, subtle, ecdsaSshFromRaw } from './hostkey';
import type { KeyAlgorithm, SigningKey } from './types';
import { Reader, Writer, fromBase64, toBase64, utf8, equalBytes } from './wire';

export { fingerprintOf };

export interface StoredKey {
  algorithm: KeyAlgorithm;
  privateKey: CryptoKey;
  publicKeyBlob: Uint8Array;
  createdAt: number;
}

export type KeyImportReason = 'encrypted' | 'unsupported' | 'invalid';

export class KeyImportError extends Error {
  constructor(
    readonly reason: KeyImportReason,
    message: string,
  ) {
    super(message);
  }
}

const ED25519_PKCS8_PREFIX = Uint8Array.of(0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20);
const OPENSSH_MAGIC = utf8('openssh-key-v1\0');

function ed25519Blob(raw: Uint8Array): Uint8Array {
  return new Writer().string('ssh-ed25519').string(raw).finish();
}

function ecdsaBlob(point: Uint8Array): Uint8Array {
  return new Writer().string('ecdsa-sha2-nistp256').string('nistp256').string(point).finish();
}

async function generateEd25519(): Promise<StoredKey> {
  const pair = (await subtle().generateKey({ name: 'Ed25519' }, false, ['sign', 'verify'])) as CryptoKeyPair;
  const raw = new Uint8Array(await subtle().exportKey('raw', pair.publicKey));
  return { algorithm: 'ssh-ed25519', privateKey: pair.privateKey, publicKeyBlob: ed25519Blob(raw), createdAt: Date.now() };
}

async function generateEcdsa(): Promise<StoredKey> {
  const pair = (await subtle().generateKey({ name: 'ECDSA', namedCurve: 'P-256' }, false, ['sign', 'verify'])) as CryptoKeyPair;
  const raw = new Uint8Array(await subtle().exportKey('raw', pair.publicKey));
  return { algorithm: 'ecdsa-sha2-nistp256', privateKey: pair.privateKey, publicKeyBlob: ecdsaBlob(raw), createdAt: Date.now() };
}

export async function generateKey(): Promise<StoredKey> {
  try {
    return await generateEd25519();
  } catch {
    return generateEcdsa();
  }
}

export function signingKeyOf(stored: StoredKey): SigningKey {
  const { algorithm, privateKey, publicKeyBlob } = stored;
  return {
    algorithm,
    publicKeyBlob,
    async sign(data) {
      if (algorithm === 'ssh-ed25519') {
        return new Uint8Array(await subtle().sign('Ed25519', privateKey, bs(data)));
      }
      const raw = new Uint8Array(await subtle().sign({ name: 'ECDSA', hash: 'SHA-256' }, privateKey, bs(data)));
      return ecdsaSshFromRaw(raw);
    },
  };
}

export function publicKeyLine(stored: StoredKey, comment = ''): string {
  const line = `${stored.algorithm} ${toBase64(stored.publicKeyBlob)}`;
  return comment ? `${line} ${comment}` : line;
}

function pemBody(text: string): Uint8Array {
  const m = /-----BEGIN OPENSSH PRIVATE KEY-----([\s\S]*?)-----END OPENSSH PRIVATE KEY-----/.exec(text);
  if (!m) {
    if (/-----BEGIN OPENSSH PRIVATE KEY-----/.test(text)) throw new KeyImportError('invalid', 'This key is cut short: copy the whole file, END line included');
    if (/-----BEGIN [A-Z ]*PRIVATE KEY-----/.test(text)) {
      throw new KeyImportError('unsupported', 'Only OpenSSH ed25519 private keys can be imported (ssh-keygen -t ed25519)');
    }
    throw new KeyImportError('invalid', 'This is not an OpenSSH private key');
  }
  try {
    return fromBase64(m[1].replace(/\s+/g, ''));
  } catch {
    throw new KeyImportError('invalid', 'The key is not valid base64');
  }
}

export async function importOpenSshPrivateKey(text: string): Promise<StoredKey> {
  const body = pemBody(text);
  let seed: Uint8Array;
  let pub: Uint8Array;
  try {
    for (let i = 0; i < OPENSSH_MAGIC.length; i++) {
      if (body[i] !== OPENSSH_MAGIC[i]) throw new KeyImportError('invalid', 'This is not an OpenSSH private key');
    }
    const r = new Reader(body.subarray(OPENSSH_MAGIC.length));
    const cipher = r.text();
    r.string();
    r.string();
    if (cipher !== 'none') throw new KeyImportError('encrypted', 'This key is passphrase-protected; remove the passphrase or generate a key in the browser');
    if (r.u32() !== 1) throw new KeyImportError('unsupported', 'Files with several keys are not supported');
    r.string();
    const priv = new Reader(r.string());
    if (priv.u32() !== priv.u32()) throw new KeyImportError('invalid', 'The key is corrupted');
    const type = priv.text();
    if (type !== 'ssh-ed25519') throw new KeyImportError('unsupported', `Only ed25519 keys can be imported, not ${type}`);
    pub = priv.string();
    const secret = priv.string();
    if (pub.length !== 32 || secret.length !== 64 || !equalBytes(secret.subarray(32), pub)) {
      throw new KeyImportError('invalid', 'The key is corrupted');
    }
    seed = secret.slice(0, 32);
  } catch (e) {
    if (e instanceof KeyImportError) throw e;
    throw new KeyImportError('invalid', 'The key is truncated or corrupted');
  }
  const der = new Uint8Array(ED25519_PKCS8_PREFIX.length + 32);
  der.set(ED25519_PKCS8_PREFIX);
  der.set(seed, ED25519_PKCS8_PREFIX.length);
  seed.fill(0);
  try {
    const privateKey = await subtle().importKey('pkcs8', bs(der), 'Ed25519', false, ['sign']);
    return { algorithm: 'ssh-ed25519', privateKey, publicKeyBlob: ed25519Blob(pub.slice()), createdAt: Date.now() };
  } catch {
    throw new KeyImportError('unsupported', 'This browser cannot import ed25519 keys');
  } finally {
    der.fill(0);
  }
}

