import type { DaemonClient } from '../daemon/client';
import type { ExtInfo } from './types';

type Client = Pick<DaemonClient, 'request'>;

class ExtensionStore {
  list = $state.raw<ExtInfo[]>([]);
  active = $derived(this.list.filter((e) => e.enabled));
}

export const extensions = new ExtensionStore();

let loading: Promise<void> | null = null;
let latest: Client | null = null;
let generation = 0;

export function reloadExtensions(client: Client | null): Promise<void> {
  generation++;
  latest = client;
  if (!client) {
    extensions.list = [];
    return loading ?? Promise.resolve();
  }
  if (loading) return loading;
  loading = (async () => {
    let done = -1;
    while (done !== generation && latest) {
      done = generation;
      const c = latest;
      let list = extensions.list;
      try {
        list = await c.request<ExtInfo[]>('GET', '/v1/extensions');
      } catch (e) {
        if ((e as { status?: number }).status === 404) list = [];
      }
      if (done === generation && latest) extensions.list = list;
    }
  })().finally(() => {
    loading = null;
  });
  return loading;
}
