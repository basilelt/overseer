import type { Api } from '../daemon/api';
import { hostId } from '../hooks';
import { app } from '../state.svelte';

/** Loads what `ask` tells about the open host into `store`, once per host unless forced. */
export async function loadStatus<T>(store: { status: T | null; host: string | null }, ask: (api: Api) => Promise<T>, force = false): Promise<void> {
  if (!app.connected || app.conn.phase !== 'connected') return;
  const host = hostId(app.conn);
  if (!force && store.host === host && store.status) return;
  if (store.host !== host) store.status = null;
  store.host = host;
  const here = app.here();
  const status = await ask(app.api).catch(() => null);
  if (here()) store.status = status;
}
