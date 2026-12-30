import { SshError } from './errors';
import { HOST_KEY_ALGORITHMS, bs, subtle } from './hostkey';
import { Reader, Writer, concat, utf8 } from './wire';

export const KEX_ALGORITHM = 'curve25519-sha256';
export const CIPHER = 'aes256-gcm@openssh.com';
export const STRICT_CLIENT = 'kex-strict-c-v00@openssh.com';
export const STRICT_SERVER = 'kex-strict-s-v00@openssh.com';
export const EXT_INFO_CLIENT = 'ext-info-c';

export const MSG = {
  DISCONNECT: 1,
  IGNORE: 2,
  UNIMPLEMENTED: 3,
  DEBUG: 4,
  SERVICE_REQUEST: 5,
  SERVICE_ACCEPT: 6,
  EXT_INFO: 7,
  KEXINIT: 20,
  NEWKEYS: 21,
  KEX_ECDH_INIT: 30,
  KEX_ECDH_REPLY: 31,
  USERAUTH_REQUEST: 50,
  USERAUTH_FAILURE: 51,
  USERAUTH_SUCCESS: 52,
  USERAUTH_BANNER: 53,
  GLOBAL_REQUEST: 80,
  REQUEST_SUCCESS: 81,
  REQUEST_FAILURE: 82,
  CHANNEL_OPEN: 90,
  CHANNEL_OPEN_CONFIRMATION: 91,
  CHANNEL_OPEN_FAILURE: 92,
  CHANNEL_WINDOW_ADJUST: 93,
  CHANNEL_DATA: 94,
  CHANNEL_EXTENDED_DATA: 95,
  CHANNEL_EOF: 96,
  CHANNEL_CLOSE: 97,
  CHANNEL_REQUEST: 98,
  CHANNEL_SUCCESS: 99,
  CHANNEL_FAILURE: 100,
} as const;

export interface KexInit {
  cookie: Uint8Array;
  kex: string[];
  hostKey: string[];
  encC2S: string[];
  encS2C: string[];
  macC2S: string[];
  macS2C: string[];
  compC2S: string[];
  compS2C: string[];
  firstFollows: boolean;
}

export function buildKexInit(first: boolean): Uint8Array {
  const w = new Writer(512).u8(MSG.KEXINIT).raw(crypto.getRandomValues(new Uint8Array(16)));
  w.nameList(first ? [KEX_ALGORITHM, EXT_INFO_CLIENT, STRICT_CLIENT] : [KEX_ALGORITHM]);
  w.nameList(HOST_KEY_ALGORITHMS);
  w.nameList([CIPHER]).nameList([CIPHER]);
  w.nameList(['hmac-sha2-256']).nameList(['hmac-sha2-256']);
  w.nameList(['none']).nameList(['none']);
  w.nameList([]).nameList([]);
  w.bool(false).u32(0);
  return w.finish();
}

export function parseKexInit(payload: Uint8Array): KexInit {
  const r = new Reader(payload);
  if (r.u8() !== MSG.KEXINIT) throw new SshError('protocol', 'not a KEXINIT message');
  const cookie = r.bytes(16).slice();
  const lists = Array.from({ length: 10 }, () => r.nameList());
  const firstFollows = r.bool();
  r.u32();
  return {
    cookie,
    kex: lists[0],
    hostKey: lists[1],
    encC2S: lists[2],
    encS2C: lists[3],
    macC2S: lists[4],
    macS2C: lists[5],
    compC2S: lists[6],
    compS2C: lists[7],
    firstFollows,
  };
}

export interface Negotiated {
  hostKeyAlgorithm: string;
  strict: boolean;
  skipGuess: boolean;
}

function lacking(what: string, theirs: string[], ours: string): SshError {
  return new SshError('unsupported', `the server offers no compatible ${what} (it has ${theirs.join(', ') || 'none'}; this client needs ${ours})`);
}

export function negotiate(server: KexInit): Negotiated {
  if (!server.kex.includes(KEX_ALGORITHM)) throw lacking('key exchange', server.kex, KEX_ALGORITHM);
  const hostKeyAlgorithm = HOST_KEY_ALGORITHMS.find((a) => server.hostKey.includes(a));
  if (!hostKeyAlgorithm) throw lacking('host key algorithm', server.hostKey, HOST_KEY_ALGORITHMS.join(', '));
  if (!server.encC2S.includes(CIPHER) || !server.encS2C.includes(CIPHER)) throw lacking('cipher', server.encC2S, CIPHER);
  if (!server.compC2S.includes('none') || !server.compS2C.includes('none')) throw lacking('compression', server.compC2S, 'none');
  const skipGuess = server.firstFollows && (server.kex[0] !== KEX_ALGORITHM || server.hostKey[0] !== hostKeyAlgorithm);
  return { hostKeyAlgorithm, strict: server.kex.includes(STRICT_SERVER), skipGuess };
}

export interface Ephemeral {
  privateKey: CryptoKey;
  publicRaw: Uint8Array;
}

export async function newEphemeral(): Promise<Ephemeral> {
  let pair: CryptoKeyPair;
  try {
    pair = (await subtle().generateKey({ name: 'X25519' }, true, ['deriveBits'])) as CryptoKeyPair;
  } catch {
    throw new SshError('unsupported', 'This browser does not support X25519 in WebCrypto; update the browser to use SSH');
  }
  return { privateKey: pair.privateKey, publicRaw: new Uint8Array(await subtle().exportKey('raw', pair.publicKey)) };
}

export async function sharedSecret(privateKey: CryptoKey, peerRaw: Uint8Array): Promise<Uint8Array> {
  if (peerRaw.length !== 32) throw new SshError('protocol', 'invalid server ephemeral key');
  try {
    const peer = await subtle().importKey('raw', bs(peerRaw), { name: 'X25519' }, false, []);
    return new Uint8Array(await subtle().deriveBits({ name: 'X25519', public: peer }, privateKey, 256));
  } catch {
    throw new SshError('protocol', 'invalid server ephemeral key');
  }
}

export interface HashInputs {
  clientId: string;
  serverId: string;
  clientKexInit: Uint8Array;
  serverKexInit: Uint8Array;
  hostKeyBlob: Uint8Array;
  clientPublic: Uint8Array;
  serverPublic: Uint8Array;
  secret: Uint8Array;
}

export async function exchangeHash(i: HashInputs): Promise<Uint8Array> {
  const w = new Writer(1024)
    .string(i.clientId)
    .string(i.serverId)
    .string(i.clientKexInit)
    .string(i.serverKexInit)
    .string(i.hostKeyBlob)
    .string(i.clientPublic)
    .string(i.serverPublic)
    .mpint(i.secret);
  return new Uint8Array(await subtle().digest('SHA-256', bs(w.finish())));
}

export interface DerivedKeys {
  ivC2S: Uint8Array;
  ivS2C: Uint8Array;
  keyC2S: Uint8Array;
  keyS2C: Uint8Array;
}

export async function deriveKeys(secret: Uint8Array, hash: Uint8Array, sessionId: Uint8Array): Promise<DerivedKeys> {
  const k = new Writer().mpint(secret).finish();
  const one = async (letter: string) => new Uint8Array(await subtle().digest('SHA-256', bs(concat(k, hash, utf8(letter), sessionId))));
  const [ivC2S, ivS2C, keyC2S, keyS2C] = await Promise.all(['A', 'B', 'C', 'D'].map(one));
  return { ivC2S, ivS2C, keyC2S, keyS2C };
}
