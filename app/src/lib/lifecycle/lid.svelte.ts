import '../i18n/parts/settings.use';
import { loadStatus } from '../host/status';
import { t } from '../i18n.svelte';
import { app } from '../state.svelte';
import type { LidPower } from '../types';
import { errorText } from '../error-text';

export const lid = $state<{ status: LidPower | null; host: string | null; busy: boolean }>({ status: null, host: null, busy: false });

export function lidAvailable(): boolean {
  return app.connected && app.conn.phase === 'connected' && app.conn.target.kind === 'local' && !app.mobile;
}

export async function loadLid(force = false) {
  if (!lidAvailable()) return;
  await loadStatus(lid, (a) => a.lidPower(), force);
}

export async function setLid(el: HTMLInputElement) {
  const on = el.checked;
  if (lid.busy) {
    el.checked = !on;
    return;
  }
  lid.busy = true;
  const here = app.here();
  try {
    const status = await app.api.setLidPower(on);
    if (here()) lid.status = status;
  } catch (e) {
    el.checked = !on;
    const error = errorText(e);
    if (here() && lid.status) lid.status = { ...lid.status, error };
    app.notify(t('settings.lidClosedFailed', { error }), 'error');
  } finally {
    lid.busy = false;
  }
}
