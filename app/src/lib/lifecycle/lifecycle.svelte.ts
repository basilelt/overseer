import '../i18n/parts/dialogs.use';
import { hostId } from '../hooks';
import { loadStatus } from '../host/status';
import { t } from '../i18n.svelte';
import { lingerOff } from './lifecycle';
import { saveSettings, settings } from '../settings/settings.svelte';
import { app } from '../state.svelte';
import type { Lifecycle, LifecyclePatch } from '../types';
import { errorText } from '../error-text';

export const lifecycle = $state<{ status: Lifecycle | null; host: string | null; busy: boolean }>({ status: null, host: null, busy: false });

export async function loadLifecycle(force = false) {
  await loadStatus(lifecycle, (a) => a.lifecycle(), force);
}

export async function patchLifecycle(patch: LifecyclePatch) {
  if (lifecycle.busy) return;
  lifecycle.busy = true;
  const here = app.here();
  try {
    const next = await app.api.patchLifecycle(patch);
    if (here()) lifecycle.status = next;
    if (next.error) app.notify(t('lifecycle.failed', { error: next.error }), 'error');
    else if (patch.autostart && lingerOff(next)) app.notify(t('lifecycle.lingerOff', { command: next.autostart.lingerCommand ?? '' }));
    else if (patch.autostart) app.notify(t('lifecycle.enabled'));
    else if (patch.autostart === false) app.notify(t('lifecycle.disabled'));
    else if (patch.linger) app.notify(t('lifecycle.lingerOn'));
  } catch (e) {
    app.notify(t('lifecycle.failed', { error: errorText(e) }), 'error');
  } finally {
    lifecycle.busy = false;
  }
}

export function keepRunningAnswered() {
  const id = hostId(app.conn);
  const offered = settings.keepRunningOffered ?? [];
  if (!offered.includes(id)) saveSettings({ keepRunningOffered: [...offered, id] });
}
