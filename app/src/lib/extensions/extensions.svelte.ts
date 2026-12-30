import type { DaemonClient } from '../daemon/client';
import { extensionsApi } from './api';
import type { ExtInfo } from './types';

class ExtensionStore {
  list = $state.raw<ExtInfo[]>([]);
  active = $derived(this.list.filter((e) => e.enabled));
}

export const extensions = new ExtensionStore();

let loading: Promise<void> | null = null;
let again = false;

export function reloadExtensions(client: Pick<DaemonClient, 'request'> | null): Promise<void> {
  if (!client) {
    extensions.list = [];
    return Promise.resolve();
  }
  if (loading) {
    again = true;
    return loading;
  }
  loading = (async () => {
    do {
      again = false;
      try {
        extensions.list = await extensionsApi(client).list();
      } catch {
        extensions.list = [];
      }
    } while (again);
  })().finally(() => {
    loading = null;
  });
  return loading;
}
