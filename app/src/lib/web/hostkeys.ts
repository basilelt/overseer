import type { KV } from './store';

export interface KnownHost {
  algorithm: string;
  fingerprint: string;
}

export class HostKeys {
  constructor(private readonly kv: KV) {}

  get(id: string): Promise<KnownHost | undefined> {
    return this.kv.get<KnownHost>('known', id);
  }

  put(id: string, k: KnownHost): Promise<void> {
    return this.kv.put('known', id, k);
  }

  forget(id: string): Promise<void> {
    return this.kv.del('known', id);
  }
}
