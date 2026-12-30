import { afterEach, describe, expect, it, vi } from 'vitest';
import { authenticate } from './auth';
import { generateKey, signingKeyOf } from './keys';
import { MSG } from './kex';
import { MockServer, connectMock, makeHostKey } from './mock-server';
import { Transport } from './transport';
import type { SigningKey } from './types';

afterEach(() => vi.restoreAllMocks());

function stub(replies: Uint8Array[]) {
  const queue = [...replies];
  const t = {
    sessionId: new Uint8Array(32).fill(7),
    sent: [] as Uint8Array[],
    cancelled: false,
    send: async (p: Uint8Array) => void t.sent.push(p),
    next: () => (queue.length ? Promise.resolve(queue.shift()!) : new Promise<Uint8Array>(() => {})),
    cancelNext: () => void (t.cancelled = true),
  };
  return t as unknown as Transport & { sent: Uint8Array[]; cancelled: boolean };
}

async function handshaken(opts: Partial<ConstructorParameters<typeof MockServer>[0]> = {}) {
  const server = new MockServer({ hostKey: await makeHostKey('ed25519'), authorized: [], ...opts });
  const t = new Transport(server.client, async () => true);
  const ready = t.start();
  server.start();
  await ready;
  return { server, t };
}

describe('authenticate', () => {
  it('signs the session id and succeeds for an authorised key', async () => {
    const key = await generateKey();
    const { server, t } = await handshaken({ authorized: [key.publicKeyBlob] });
    await authenticate(t, 'me', signingKeyOf(key));
    expect(server.log).toContain('service:ssh-userauth');
    expect(server.log).toContain('auth:me:publickey');
    t.close();
  });

  it('rejects with the auth code and lists the remaining methods when the key is not authorised', async () => {
    const key = await generateKey();
    const { t } = await handshaken();
    await expect(authenticate(t, 'me', signingKeyOf(key))).rejects.toMatchObject({
      code: 'auth',
      message: expect.stringContaining('publickey, password'),
    });
    expect(t.isClosed).toBe(false);
    t.close();
  });

  it('names the user the server refused', async () => {
    const key = await generateKey();
    const { t } = await handshaken();
    await expect(authenticate(t, 'root', signingKeyOf(key))).rejects.toThrow('for root');
    t.close();
  });

  it('rejects when the key signs with an algorithm the server does not know', async () => {
    const key = await generateKey();
    const { t } = await handshaken({ authorized: [key.publicKeyBlob] });
    const wrong: SigningKey = { ...signingKeyOf(key), sign: async () => new Uint8Array(64) };
    await expect(authenticate(t, 'me', wrong)).rejects.toMatchObject({ code: 'auth' });
    t.close();
  });

  it('refuses when the transport has no session id yet', async () => {
    const key = await generateKey();
    const server = new MockServer({ hostKey: await makeHostKey('ed25519') });
    const t = new Transport(server.client, async () => true);
    await expect(authenticate(t, 'me', signingKeyOf(key))).rejects.toMatchObject({ code: 'protocol', message: 'no session id' });
  });

  it('sees through the authentication banner', async () => {
    const key = await generateKey();
    const { t } = await handshaken({ authorized: [key.publicKeyBlob], authBanner: 'Be nice' });
    await expect(authenticate(t, 'me', signingKeyOf(key))).resolves.toBeUndefined();
    t.close();
  });

  it('fails with the closed code when the relay drops during authentication', async () => {
    const key = await generateKey();
    const { server, t } = await handshaken({ authorized: [key.publicKeyBlob] });
    const p = authenticate(t, 'me', signingKeyOf(key));
    server.dropConnection('relay closed');
    await expect(p).rejects.toMatchObject({ code: 'closed' });
  });

  it('rejects an unexpected reply to the service request', async () => {
    const key = await generateKey();
    const t = stub([Uint8Array.of(MSG.REQUEST_FAILURE)]);
    await expect(authenticate(t, 'me', signingKeyOf(key))).rejects.toMatchObject({ code: 'protocol', message: expect.stringContaining('after the service request') });
  });

  it('rejects an unexpected message while waiting for the verdict', async () => {
    const key = await generateKey();
    const t = stub([Uint8Array.of(MSG.SERVICE_ACCEPT), Uint8Array.of(MSG.IGNORE)]);
    await expect(authenticate(t, 'me', signingKeyOf(key))).rejects.toMatchObject({ code: 'protocol', message: expect.stringContaining('during authentication') });
    expect(t.cancelled).toBe(false);
  });

  it('skips banners and stops waiting once the server says success', async () => {
    const key = await generateKey();
    const t = stub([Uint8Array.of(MSG.SERVICE_ACCEPT), Uint8Array.of(MSG.USERAUTH_BANNER), Uint8Array.of(MSG.USERAUTH_SUCCESS)]);
    await expect(authenticate(t, 'me', signingKeyOf(key))).resolves.toBeUndefined();
    expect(t.cancelled).toBe(true);
    expect(t.sent.map((p) => p[0])).toEqual([MSG.SERVICE_REQUEST, MSG.USERAUTH_REQUEST]);
  });

  it('is what connecting runs: an unauthorised key never reaches an exec', async () => {
    const other = await generateKey();
    await expect(connectMock({ authorized: [other.publicKeyBlob] })).rejects.toMatchObject({ code: 'auth' });
  });
});

describe('authenticate with a throwing signer', () => {
  it('passes the signer error on and leaves the transport open for the caller to close', async () => {
    const key = await generateKey();
    const { t } = await handshaken({ authorized: [key.publicKeyBlob] });
    const boom: SigningKey = {
      ...signingKeyOf(key),
      sign: async () => {
        throw new Error('key vanished');
      },
    };
    await expect(authenticate(t, 'me', boom)).rejects.toThrow('key vanished');
    t.close();
  });
});

