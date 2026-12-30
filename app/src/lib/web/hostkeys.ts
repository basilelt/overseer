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
    const split = (k: string) => [k.slice(0, k.lastIndexOf('/') + 1), k.slice(k.lastIndexOf('/') + 1)];
    const address = split(id)[1];
    const others = (await this.kv.keys('known')).filter((k) => k !== id && split(k)[1] === address);
    const found = await Promise.all(others.map(async (k) => ({ relay: split(k)[0].slice(0, -1), known: await this.get(k) })));
    return found.flatMap(({ relay, known }) => (known ? [{ ...known, relay }] : []));
  }

  put(id: string, k: KnownHost): Promise<void> {
    return this.kv.put('known', id, k);
  }

  forget(id: string): Promise<void> {
    return this.kv.del('known', id);
  }
}
