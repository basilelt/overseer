import type { DeviceKey } from '../types';
import { fingerprintOf, generateKey, importOpenSshPrivateKey, publicKeyLine, signingKeyOf, type StoredKey } from './ssh/keys';
import type { SigningKey } from './ssh/types';
import type { KV } from './store';

export const KEY_COMMENT = 'overseer-web';

export function installCommand(line: string): string {
  return `mkdir -p ~/.ssh && chmod 700 ~/.ssh && echo '${line}' >> ~/.ssh/authorized_keys && chmod 600 ~/.ssh/authorized_keys`;
}

export class KeyStore {
  private cached: Promise<StoredKey> | undefined;

  constructor(private readonly kv: KV) {}

  current(): Promise<StoredKey | undefined> {
    return this.kv.get<StoredKey>('keys', 'device');
  }

  ensure(): Promise<StoredKey> {
    return (this.cached ??= this.current()
      .then(async (k) => k ?? this.save(await generateKey()))
      .catch((e) => {
        this.cached = undefined;
        throw e;
      }));
  }

  async replace(): Promise<StoredKey> {
    return (this.cached = this.save(await generateKey()));
  }

  async import(pem: string): Promise<StoredKey> {
    const key = await importOpenSshPrivateKey(pem);
    return (this.cached = this.save(key));
  }

  signing(k: StoredKey): SigningKey {
    return signingKeyOf(k);
  }

  private async save(k: StoredKey): Promise<StoredKey> {
    await this.kv.put('keys', 'device', k);
    return k;
  }

  async describe(k: StoredKey): Promise<DeviceKey> {
    const publicKey = publicKeyLine(k, KEY_COMMENT);
    const fingerprint = await fingerprintOf(k.publicKeyBlob);
    const kind = k.algorithm === 'ssh-ed25519' ? 'ed25519' : 'ecdsa-p256';
    return { kind, weak: false, publicKey, fingerprint, installCommand: installCommand(publicKey), keys: [{ publicKey, fingerprint, kind, weak: false }], previous: [], hosts: [] };
  }
}
