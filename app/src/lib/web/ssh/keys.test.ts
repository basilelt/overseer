import { describe, expect, it, vi } from 'vitest';
import { KeyImportError, fingerprintOf, generateKey, importOpenSshPrivateKey, publicKeyLine, signingKeyOf } from './keys';
import { verifySignature, wrapSignature } from './hostkey';
import { fromBase64, toBase64, utf8 } from './wire';

const ED25519 = `-----BEGIN OPENSSH PRIVATE KEY-----
b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtzc2gtZW
QyNTUxOQAAACBcv4d7+Id9MXNExqSxiCfDVPhF1iUlUDctq7rxD6wXOQAAAJAXjmHhF45h
4QAAAAtzc2gtZWQyNTUxOQAAACBcv4d7+Id9MXNExqSxiCfDVPhF1iUlUDctq7rxD6wXOQ
AAAEBvuz2WNd6rXq83YovodyjeHj1qjDThRO+nsNlYWdUaBly/h3v4h30xc0TGpLGIJ8NU
+EXWJSVQNy2ruvEPrBc5AAAAB3Rlc3RAZngBAgMEBQY=
-----END OPENSSH PRIVATE KEY-----
`;
const ED25519_PUB = 'ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIFy/h3v4h30xc0TGpLGIJ8NU+EXWJSVQNy2ruvEPrBc5 test@fx';

const ENCRYPTED = `-----BEGIN OPENSSH PRIVATE KEY-----
b3BlbnNzaC1rZXktdjEAAAAACmFlczI1Ni1jdHIAAAAGYmNyeXB0AAAAGAAAABCiD3BJph
WM2MpGH6bWeau4AAAAGAAAAAEAAAAzAAAAC3NzaC1lZDI1NTE5AAAAIDy67ttzXwC14wsN
ucc/dlRBe1YNuHsw0LRf5IPAyewHAAAAoNMUy57A432yvOqYCy5iVPMhTMGJUCVl/XILrE
raoCm4AAb4nLMBcEVPTeZpoDeWClzP1evRyip/JtC6h/OGhnzfpRJPsbCDlfv5B4xn5Kch
dhcBbDAJS76fIBdLka0nTel76GSlLeC6GKGjsjjD635zo3hRvALWcuBvo7ASDAEclil4h5
iFw1PbahytDEjuaepwuDDCyg+emz/48Wvg8+U=
-----END OPENSSH PRIVATE KEY-----
`;

const ECDSA = `-----BEGIN OPENSSH PRIVATE KEY-----
b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAaAAAABNlY2RzYS
1zaGEyLW5pc3RwMjU2AAAACG5pc3RwMjU2AAAAQQTHHD5zlZ2VbepCKouqSYvSBJegAJrz
0yF11DsEtS4SXILmSOjXTnOOCHLCCdKz3Pw52jVkk5o1hisX2onh2fclAAAAsLaWFRe2lh
UXAAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBMccPnOVnZVt6kIq
i6pJi9IEl6AAmvPTIXXUOwS1LhJcguZI6NdOc44IcsIJ0rPc/DnaNWSTmjWGKxfaieHZ9y
UAAAAhAJQLYsG51AWFuxgHsZ6ZuA4tjDleQ0eVgqQ9wvAnnBvdAAAAEmJhc2lsZUB3b3Jr
c3RhdGlvbgECAwQF
-----END OPENSSH PRIVATE KEY-----
`;

async function reason(text: string): Promise<string> {
  try {
    await importOpenSshPrivateKey(text);
  } catch (e) {
    expect(e).toBeInstanceOf(KeyImportError);
    return (e as KeyImportError).reason;
  }
  return 'imported';
}

describe('importOpenSshPrivateKey', () => {
  it('imports an unencrypted ed25519 key as non-extractable and keeps the public key', async () => {
    const k = await importOpenSshPrivateKey(ED25519);
    expect(k.algorithm).toBe('ssh-ed25519');
    expect(k.privateKey.extractable).toBe(false);
    expect(publicKeyLine(k, 'test@fx')).toBe(ED25519_PUB);
    expect(await fingerprintOf(k.publicKeyBlob)).toBe('SHA256:p04pS6VPhDZGjIMWfOMnnK4g64aAvhLRYwC7kg9A7kw');
  });

  it('signs with the imported key so that its public key verifies the signature', async () => {
    const k = await importOpenSshPrivateKey(ED25519);
    const sig = await signingKeyOf(k).sign(utf8('hello'));
    expect(sig).toHaveLength(64);
    expect(await verifySignature('ssh-ed25519', k.publicKeyBlob, wrapSignature('ssh-ed25519', sig), utf8('hello'))).toBe(true);
  });

  it('reports encrypted keys', async () => {
    expect(await reason(ENCRYPTED)).toBe('encrypted');
  });

  it('reports a key cut short as invalid', async () => {
    expect(await reason('-----BEGIN OPENSSH PRIVATE KEY-----\nAAAA')).toBe('invalid');
  });

  it('reports other key types as unsupported', async () => {
    expect(await reason(ECDSA)).toBe('unsupported');
    expect(await reason('-----BEGIN RSA PRIVATE KEY-----\nAAAA\n-----END RSA PRIVATE KEY-----')).toBe('unsupported');
  });

  it('reports garbage, truncated and corrupted input as invalid', async () => {
    expect(await reason('hello')).toBe('invalid');
    expect(await reason('-----BEGIN OPENSSH PRIVATE KEY-----\n***\n-----END OPENSSH PRIVATE KEY-----')).toBe('invalid');
    expect(await reason('-----BEGIN OPENSSH PRIVATE KEY-----\nAAAA\n-----END OPENSSH PRIVATE KEY-----')).toBe('invalid');
    const lines = ED25519.trim().split('\n');
    expect(await reason([lines[0], ...lines.slice(1, 3), lines[lines.length - 1]].join('\n'))).toBe('invalid');
    const body = fromBase64(ED25519.split('\n').slice(1, -2).join(''));
    body[body.length - 18] ^= 1;
    expect(await reason(`-----BEGIN OPENSSH PRIVATE KEY-----\n${toBase64(body)}\n-----END OPENSSH PRIVATE KEY-----`)).toBe('invalid');
  });

  it('explains an environment that cannot import ed25519', async () => {
    vi.spyOn(crypto.subtle, 'importKey').mockRejectedValueOnce(new Error('nope'));
    expect(await reason(ED25519)).toBe('unsupported');
  });
});

describe('generateKey', () => {
  it('creates a non-extractable key whose signatures verify', async () => {
    const k = await generateKey();
    expect(k.privateKey.extractable).toBe(false);
    expect(k.createdAt).toBeGreaterThan(0);
    const sig = await signingKeyOf(k).sign(utf8('data'));
    expect(await verifySignature(k.algorithm, k.publicKeyBlob, wrapSignature(k.algorithm, sig), utf8('data'))).toBe(true);
    expect(publicKeyLine(k)).toMatch(/^ssh-ed25519 AAAA\S+$/);
  });

  it('survives a structured clone like an IndexedDB round trip', async () => {
    const k = await generateKey();
    const copy = structuredClone(k);
    const sig = await signingKeyOf(copy).sign(utf8('x'));
    expect(await verifySignature(copy.algorithm, copy.publicKeyBlob, wrapSignature(copy.algorithm, sig), utf8('x'))).toBe(true);
  });

  it('falls back to ECDSA P-256 when Ed25519 is unavailable', async () => {
    const real = crypto.subtle.generateKey.bind(crypto.subtle);
    vi.spyOn(crypto.subtle, 'generateKey').mockImplementation(((alg: AlgorithmIdentifier, ...rest: unknown[]) => {
      if ((alg as { name: string }).name === 'Ed25519') return Promise.reject(new Error('unsupported'));
      return (real as (...a: unknown[]) => Promise<CryptoKeyPair>)(alg, ...rest);
    }) as typeof crypto.subtle.generateKey);
    const k = await generateKey();
    expect(k.algorithm).toBe('ecdsa-sha2-nistp256');
    expect(k.privateKey.extractable).toBe(false);
    const sig = await signingKeyOf(k).sign(utf8('data'));
    expect(await verifySignature(k.algorithm, k.publicKeyBlob, wrapSignature(k.algorithm, sig), utf8('data'))).toBe(true);
    expect(publicKeyLine(k, 'c')).toMatch(/^ecdsa-sha2-nistp256 AAAA\S+ c$/);
  });
});
