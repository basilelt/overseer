import '../i18n/parts/settings.use';
import { t } from '../i18n.svelte';
import { saveSettings, settings } from '../settings/settings.svelte';
import type { app as AppState } from '../state.svelte';
import type { HostTarget } from '../types';
import { hostKey } from '../window';
import { hostName } from './hosts';

type App = typeof AppState;

/** Once per host: its ssh config forwards the agent, and the app connected without it. */
export function noteAgentForward(app: App, target: HostTarget) {
  const host = target.host;
  if (!host || host in (settings.agentForward ?? {})) return;
  saveSettings({ agentForward: { ...settings.agentForward, [host]: false } });
  app.notice(
    { kind: 'update', title: t('settings.agentForwardOff', { host: hostName(target) }), body: t('settings.agentForwardWhere'), toast: true },
    { label: t('settings.agentForwardKeep'), run: () => void setAgentForward(app, host, true) },
  );
}

export async function setAgentForward(app: App, host: string, on: boolean) {
  saveSettings({ agentForward: { ...settings.agentForward, [host]: on } });
  const key = hostKey({ kind: 'ssh', host });
  if (app.connected && hostKey(app.conn.target) === key) return app.connect(app.conn.target);
  const other = app.others.find((l) => l.key === key);
  if (!other) return;
  await app.removeHost(key);
  await app.addHost(other.target, false);
}
