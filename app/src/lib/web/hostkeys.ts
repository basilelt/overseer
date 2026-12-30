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

  /** What the same address presented through another relay, by relay. */
  async elsewhere(id: string): Promise<(KnownHost & { relay: string })[]> {
    const found = await Promise.all((await this.addresses(id)).map(async (k) => ({ relay: k.slice(0, Math.max(0, k.lastIndexOf('/'))), known: await this.get(k) })));
    return found.flatMap(({ relay, known }) => (known ? [{ ...known, relay }] : []));
  }

  private async addresses(id: string): Promise<string[]> {
    const address = (k: string) => k.slice(k.lastIndexOf('/') + 1);
    return (await this.kv.keys('known')).filter((k) => k !== id && address(k) === address(id));
  }

  put(id: string, k: KnownHost): Promise<void> {
    return this.kv.put('known', id, k);
  }

  async forget(id: string): Promise<void> {
    await Promise.all([id, ...(await this.addresses(id))].map((k) => this.kv.del('known', k)));
  }
}
