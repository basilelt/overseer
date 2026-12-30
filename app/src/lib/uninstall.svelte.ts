import './i18n/parts/dialogs.use';
import { isTauri } from './platform';
import { t } from './i18n.svelte';
import { app } from './state.svelte';
import type { HostTarget, UninstallReport } from './types';
import { errorText } from './error-text';

export type UninstallPhase = 'idle' | 'planning' | 'confirm' | 'applying' | 'done' | 'error';

export const uninstall = $state<{ phase: UninstallPhase; report: UninstallReport | null; error: string; target: HostTarget | null }>({ phase: 'idle', report: null, error: '', target: null });

let sameHost = () => true;

function fail(e: unknown) {
  uninstall.error = errorText(e) || t('uninstall.failed');
  uninstall.phase = 'error';
}

export function resetUninstall() {
  if (uninstall.phase === 'planning' || uninstall.phase === 'applying') return;
  uninstall.phase = 'idle';
  uninstall.target = null;
  uninstall.report = null;
  uninstall.error = '';
}

export async function planUninstall() {
  if (uninstall.phase !== 'idle') return;
  uninstall.phase = 'planning';
  sameHost = app.here();
  uninstall.target = app.conn.target;
  try {
    uninstall.report = await app.api.uninstall(true);
    uninstall.phase = 'confirm';
  } catch (e) {
    fail(e);
  }
}

export async function applyUninstall() {
  if (uninstall.phase !== 'confirm') return;
  if (!sameHost()) {
    uninstall.phase = 'idle';
    return planUninstall();
  }
  uninstall.phase = 'applying';
  try {
    uninstall.report = await app.api.uninstall(false);
    uninstall.phase = 'done';
    if (!sameHost()) return;
    await app.disconnect();
  } catch (e) {
    fail(e);
  }
}

export function canQuit(): boolean {
  return isTauri() && (uninstall.target ?? app.conn.target).kind === 'local';
}

export async function quitApp() {
  try {
    const { exit } = await import('@tauri-apps/plugin-process');
    await exit(0);
  } catch (e) {
    fail(e);
  }
}
