import type { DaemonClient } from '../daemon/client';
import { app } from '../state.svelte';
import { t } from '../i18n.svelte';
import { isDemo } from '../daemon/demo';
import { tour } from '../tour/tour.svelte';
import { KEY_WEAK_KEY_SNOOZE, readItem, writeItem } from '../storage';

export const SNOOZE_MS = 7 * 24 * 60 * 60 * 1000;

export interface Gate {
  mobile: boolean;
  demo: boolean;
  tour: boolean;
  prompt: boolean;
  overlay: boolean;
}

export function eligible(g: Gate): boolean {
  return g.mobile && !g.demo && !g.tour && !g.prompt && !g.overlay;
}

export function snoozed(now = Date.now()): boolean {
  const until = Number(readItem(KEY_WEAK_KEY_SNOOZE));
  return Number.isFinite(until) && until > now;
}

class WeakKeyPrompt {
  open = $state(false);
  kind = $state('');
  checked = false;

  sync(): void {
    const ok = eligible({ mobile: app.mobile, demo: isDemo(), tour: !!tour.phase || !!tour.pending(), prompt: !!app.conn.prompt, overlay: !!app.overlay });
    if (ok && app.client) void this.check(app.client);
  }

  change(): void {
    this.dismiss();
    app.open('connect', 'devicekey');
  }

  async check(client: DaemonClient | null): Promise<void> {
    if (this.checked || !client) return;
    this.checked = true;
    try {
      const key = await client.deviceKey();
      if (key.previousError) app.notify(t('app.previousKeyUnreadable'), 'error');
      if (key.weak && !snoozed()) {
        this.kind = key.kind;
        this.open = true;
      }
    } catch {}
  }

  snooze(now = Date.now()): void {
    writeItem(KEY_WEAK_KEY_SNOOZE, String(now + SNOOZE_MS));
    this.open = false;
  }

  dismiss(): void {
    this.open = false;
  }

  reset(): void {
    this.open = false;
    this.kind = '';
    this.checked = false;
  }
}

export const weakKey = new WeakKeyPrompt();
