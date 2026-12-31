import { center } from './notifications.svelte';
import type { EntryInput } from './notifications';
import { isMuted, kindOf, MAX_COOLDOWN_S, route, toggleMute, type NotifyKind } from './notify-prefs';
import { saveSettings, settings } from '../settings/settings.svelte';
import type { app as App, ToastAction } from '../state.svelte';
import { hostKey } from '../window';
import { itemsOf } from '../host/host-items';

type AppLike = typeof App;

export function cooldownGate(now: () => number = Date.now, max = 500) {
  const last = new Map<string, number>();
  return (slot: string, ms: number): number => {
    const t0 = now();
    const left = (last.get(slot) ?? -Infinity) + ms - t0;
    if (left > 0) return left;
    last.delete(slot);
    last.set(slot, t0);
    if (last.size > max) last.delete(last.keys().next().value!);
    return 0;
  };
}

const cooldown = cooldownGate(() => Date.now());
const later = new Map<string, ReturnType<typeof setTimeout>>();

export const hasFocus = () => typeof document !== 'undefined' && document.hasFocus();

export const hostOf = (app: AppLike) => hostKey(app.conn.target);

function membership(app: AppLike, host: string) {
  const link = host === hostOf(app) ? undefined : app.others.find((l) => l.key === host);
  return {
    workspaceOf: (k: string) => (link ? itemsOf(link).itemWs : app.listedWs).get(k),
    groupsOf: (k: string) => (link ?? app).ws.groups.filter((g) => g.members.includes(k)).map((g) => g.id),
  };
}

export function mutedList(app: AppLike, host = hostOf(app)): string[] {
  return settings.notifyMuted[host] ?? [];
}

export function isTargetMuted(app: AppLike, target: string, host?: string): boolean {
  return mutedList(app, host).includes(target);
}

export function toggleTargetMute(app: AppLike, target: string, host = hostOf(app)) {
  saveSettings({ notifyMuted: toggleMute(settings.notifyMuted, host, target) });
}

export interface OsNote {
  kind: NotifyKind;
  title: string;
  body?: string;
  target?: string;
  host?: string;
}

export interface NoticeInput extends EntryInput {
  target?: string;
  host?: string;
  toast?: boolean;
  /** Set for a question: when the gap holds its system notification back, it is sent once the gap ends if this still holds. */
  due?: () => boolean;
}

export function dispatch(app: AppLike, input: NoticeInput, show: (text: string, kind: 'info' | 'error', action?: ToastAction) => void, action?: ToastAction): boolean {
  const { target: explicit, host: from, toast, due, ...entry } = input;
  const kind = kindOf(entry.kind);
  const host = from ?? hostOf(app);
  const target = explicit ?? (entry.action?.kind === 'line' ? entry.action.key : undefined);
  const routed = () => {
    const focused = hasFocus();
    return route(kind, settings, {
      focused,
      watching: focused && !!target && target === app.selectedKey,
      muted: isMuted(mutedList(app, host), target, membership(app, host)),
      now: new Date(),
    });
  };
  const r = routed();
  if (r === 'off') return false;
  const row = { ...entry, coalesce: entry.coalesce ?? target, quiet: entry.quiet || r === 'silent' };
  if (!center.add(row)) return false;
  const fallback = () => {
    if (toast ?? settings.notifyBackgroundToasts) show(entry.title, entry.kind === 'failed' || entry.kind === 'error' ? 'error' : 'info', action);
  };
  if (r === 'app') fallback();
  else if (r === 'os') {
    const slot = `${entry.kind}|${target ?? entry.coalesce ?? entry.title}`;
    const send = () => {
      clearTimeout(later.get(slot));
      later.delete(slot);
      const left = cooldown(slot, Math.min(MAX_COOLDOWN_S, Math.max(0, settings.notifyCooldown)) * 1000);
      if (left > 0) {
        if (due)
          later.set(
            slot,
            setTimeout(() => {
              later.delete(slot);
              const now = due() ? routed() : 'off';
              if (now === 'os') send();
              else if (now === 'app') fallback();
            }, left),
          );
        return;
      }
      import('./os-send')
        .then((m) => m.sendOs(app, { kind, title: entry.title, body: [entry.source, entry.body].filter(Boolean).join(' · '), target, host }))
        .then((ok) => ok || fallback())
        .catch(fallback);
    };
    send();
  }
  return true;
}
