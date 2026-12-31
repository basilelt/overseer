import { agentName } from '../agents';
import { isTauri } from '../platform';
import { t } from '../i18n.svelte';
import type { Snapshot } from '../reduce';
import { settings, type Settings } from '../settings/settings.svelte';
import type { app as App } from '../state.svelte';
import type { AcpRow, DaemonEvent, LocalLine } from '../types';
import { acpKey, acpName, acpWaits, isAcpKey, waitingRow } from '../session/acp-rows';
import { allIdle } from '../workspace/workspaces';
import { MAX_COOLDOWN_S } from './notify-prefs';
import { KEY_NOTIFIED, localStore } from '../storage';
import { isTesting } from '../kanban/task-status';
import { lineKey, termKey, isLineKey } from '../session/keys';
import { hostKey } from '../window';
import { hostName } from '../host/hosts';

export type NoticeKind = 'needsInput' | 'taskTesting' | 'finished' | 'failed' | 'allIdle';

export interface Notice {
  kind: NoticeKind;
  key: string | null;
  title: string;
  body: string;
  target?: string;
  ask?: number;
  /** The host it came from, once it goes through a gate. */
  host?: string;
}

export interface Prefs {
  notifyNeedsInput: boolean;
  notifyFinished: boolean;
  notifyFailed: boolean;
}

export function prefsOf(s: Pick<Settings, 'notifyKinds'>): Prefs {
  return { notifyNeedsInput: s.notifyKinds.needsInput !== 'off', notifyFinished: s.notifyKinds.finished !== 'off', notifyFailed: s.notifyKinds.failed !== 'off' };
}

function lineTitle(l: LocalLine): string {
  return l.local?.titleOverride || l.local?.title || l.line.ticketKey || l.line.branch || l.line.id;
}

export type PlaceOf = (l: LocalLine) => string | undefined;

export function folderName(l: LocalLine): string | undefined {
  const p = l.line.worktreePath;
  if (!p || p === 'unknown') return undefined;
  return p.replace(/[\\/]+$/, '').split(/[\\/]/).pop() || undefined;
}

const gone = (l: LocalLine) => l.line.state === 'held' || l.line.state === 'hung-up';

function describe(l: LocalLine, place: string | undefined, extra?: string): string {
  const title = lineTitle(l);
  return [title !== place ? title : '', place, extra].filter(Boolean).join(' · ');
}

export interface Change<T> {
  item: T;
  before: T | undefined;
}

export function changes<T>(prev: readonly T[], next: readonly T[], id: (x: T) => string): Change<T>[] {
  if (prev === next) return [];
  const out: Change<T>[] = [];
  let i = 0;
  if (prev.length === next.length) {
    for (; i < next.length; i++) {
      const a = prev[i];
      const b = next[i];
      if (a === b) continue;
      if (id(a) !== id(b)) break;
      out.push({ item: b, before: a });
    }
    if (i === next.length) return out;
    out.length = 0;
  }
  const byId = new Map(prev.map((x) => [id(x), x]));
  for (const item of next) {
    const before = byId.get(id(item));
    if (before !== item) out.push({ item, before });
  }
  return out;
}

const lineId = (l: LocalLine) => l.line.id;
const byOwnId = (x: { id: string }) => x.id;

export function notificationsFor(prev: Snapshot, next: Snapshot, prefs: Prefs, placeOf: PlaceOf = folderName): Notice[] {
  const out: Notice[] = [];
  const lines = prefs.notifyNeedsInput || prefs.notifyFinished ? changes(prev.lines, next.lines, lineId) : [];
  if (prefs.notifyNeedsInput) {
    for (const { item: l, before } of lines) {
      if (!l.local?.needsInput || before?.local?.needsInput || gone(l)) continue;
      const agent = agentName([], l.line.agent);
      out.push({ kind: 'needsInput', key: lineKey(l.line.id), title: t('notify.needsInput', { title: agent }), body: describe(l, placeOf(l), next.activity[l.line.id]?.status) });
    }
  }
  if (prefs.notifyFinished) {
    for (const { item: l, before } of lines) {
      if (!before?.local?.busy || l.local?.busy !== false || l.local?.needsInput || gone(l)) continue;
      const agent = agentName([], l.line.agent);
      const place = placeOf(l);
      const title = place ? t('notify.agentFinished', { agent, place }) : t('notify.agentDone', { agent });
      out.push({ kind: 'finished', key: lineKey(l.line.id), title, body: lineTitle(l) === place ? '' : lineTitle(l) });
    }
    for (const { item: task, before } of changes(prev.tasks, next.tasks, byOwnId)) {
      if (!isTesting(task.status) || (before ? isTesting(before.status) : false)) continue;
      const key = task.lineId ? lineKey(task.lineId) : null;
      out.push({ kind: 'taskTesting', key, title: t('notify.taskTesting', { n: task.number }), body: task.title, target: key ?? `task:${task.id}` });
    }
  }
  for (const { item: term, before } of changes(prev.terms, next.terms, byOwnId)) {
    if (!term.exited || before?.exited || (!term.lineId && !term.taskId)) continue;
    const ok = (term.exitCode ?? 0) === 0;
    if (ok ? !prefs.notifyFinished : !prefs.notifyFailed) continue;
    const title = term.titleOverride || term.title || term.cmd.join(' ');
    out.push({
      kind: ok ? 'finished' : 'failed',
      key: term.lineId ? lineKey(term.lineId) : termKey(term.id),
      title: t(ok ? 'notify.finished' : 'notify.failed', { title }),
      body: ok ? '' : t('term.exited', { code: term.exitCode ?? '?' }),
    });
  }
  if (prev.acp && next.acp) for (const c of changes(prev.acp, next.acp, byOwnId)) out.push(...acpNotices(c, prefs));
  return out;
}

function acpNotices({ item: r, before }: Change<AcpRow>, prefs: Prefs): Notice[] {
  const key = acpKey(r.id);
  const place = r.cwd.replace(/[\\/]+$/, '').split(/[\\/]/).pop();
  const body = [r.title?.trim(), place].filter(Boolean).join(' · ');
  const title = acpName(r);
  const known = !!before && acpWaits(before) && before.ask === r.ask;
  if (acpWaits(r)) return prefs.notifyNeedsInput && !known ? [{ kind: 'needsInput', key, title: t('notify.needsInput', { title }), body, ask: r.ask ?? undefined }] : [];
  if (r.parent || !before || (before.state !== 'busy' && before.state !== 'starting')) return [];
  const why = r.turnError || (r.state === 'failed' || r.state === 'stopped' ? r.error : '');
  if (why && r.state !== 'busy' && r.state !== 'starting') return prefs.notifyFailed ? [{ kind: 'failed', key, title: t('notify.failed', { title }), body: why }] : [];
  if (before.state !== 'busy' || r.state !== 'ready' || !prefs.notifyFinished) return [];
  return [{ kind: 'finished', key, title: place ? t('notify.agentFinished', { agent: title, place }) : t('notify.agentDone', { agent: title }), body: r.title?.trim() ?? '' }];
}

export function needsInputCount(s: Snapshot): number {
  return s.lines.filter((l) => l.local?.needsInput && l.line.state !== 'hung-up').length + (s.acp?.filter(acpWaits).length ?? 0);
}

export function idleTransitions(before: Map<string, boolean>, after: Map<string, boolean>): string[] {
  return [...after].filter(([k, v]) => v && before.get(k) === false).map(([k]) => k);
}

function idleWatch(a: typeof App): Map<string, boolean> {
  const out = new Map<string, boolean>();
  for (const w of a.ws.workspaces) if (w.notifyIdle) out.set(`w:${w.id}`, allIdle(a.membersOf(w.id)));
  for (const g of a.ws.groups) if (g.notifyIdle) out.set(`g:${g.id}`, allIdle(a.groupItems(g.id)));
  return out;
}

export interface KV {
  getItem(k: string): string | null;
  setItem(k: string, v: string): void;
}

const SEEN_KEY = KEY_NOTIFIED;
const SEEN_MAX = 500;
const SETTLE_MS = 1500;
const COOLDOWN_MS = 20_000;

export function stillDue(s: Snapshot, n: Notice): boolean {
  if (isAcpKey(n.key) && n.kind === 'needsInput') {
    const r = waitingRow(n.key!, s.acp);
    return !!r && (r.ask ?? undefined) === n.ask;
  }
  if (!isLineKey(n.key) || (n.kind !== 'needsInput' && n.kind !== 'finished')) return true;
  const l = s.lines.find((x) => lineKey(x.line.id) === n.key);
  if (!l || gone(l)) return false;
  return n.kind === 'needsInput' ? !!l.local?.needsInput : !l.local?.busy && !l.local?.needsInput;
}

/** Whether it still holds on the host it came from, which may have become the active or a background one since. */
export function dueOn(app: typeof App, n: Notice): boolean {
  const data = hostKey(app.conn.target) === n.host ? app.data : app.others.find((l) => l.key === n.host)?.data;
  return !!data && stillDue(data, n);
}

export interface Gate {
  push(n: Notice, at: string): void;
  stop(): void;
}

export function notifyGate(send: (n: Notice, id: string) => void, due: (n: Notice) => boolean, store: KV | undefined, now: () => number = Date.now, cooldown: () => number = () => COOLDOWN_MS): Gate {
  const stored = (): string[] => {
    try {
      const raw = JSON.parse(store?.getItem(SEEN_KEY) ?? '[]');
      if (Array.isArray(raw)) return raw.filter((x) => typeof x === 'string').slice(-SEEN_MAX);
    } catch {}
    return [];
  };
  const seen = stored();
  const known = new Set(seen);
  const last = new Map<string, number>();
  const pending = new Map<string, { n: Notice; id: string; timer: ReturnType<typeof setTimeout> }>();
  const remember = (id: string) => {
    known.add(id);
    seen.push(id);
    if (seen.length > SEEN_MAX) known.delete(seen.shift()!);
    try {
      // The gates of other hosts and windows keep theirs in the same list.
      store?.setItem(SEEN_KEY, JSON.stringify([...stored(), id].slice(-SEEN_MAX)));
    } catch {}
  };
  const fire = (slot: string) => {
    const p = pending.get(slot);
    pending.delete(slot);
    if (!p || known.has(p.id) || stored().includes(p.id)) return;
    const wanted = due(p.n);
    // An agent restarted by an update asks the same question again a moment later.
    if (!wanted && p.n.ask) return;
    remember(p.id);
    if (!wanted || (!p.n.ask && now() - (last.get(slot) ?? -Infinity) < cooldown())) return;
    last.set(slot, now());
    send(p.n, p.id);
  };
  return {
    push(n, at) {
      const slot = `${n.kind}|${n.key ?? n.title}`;
      const id = `${slot}|${n.ask ?? at}`;
      if (known.has(id)) return;
      clearTimeout(pending.get(slot)?.timer);
      pending.set(slot, { n, id, timer: setTimeout(() => fire(slot), SETTLE_MS) });
    },
    stop() {
      for (const p of pending.values()) clearTimeout(p.timer);
      pending.clear();
    },
  };
}

export function placeIn(app: typeof App): PlaceOf {
  return (l) => {
    const id = app.itemWs.get(lineKey(l.line.id));
    return app.ws.workspaces.find((w) => w.id === id)?.name || folderName(l);
  };
}

const baseTitle = typeof document !== 'undefined' ? document.title : '';

async function setBadge(count: number) {
  if (isTauri()) {
    try {
      const { getCurrentWindow } = await import('@tauri-apps/api/window');
      await getCurrentWindow().setBadgeCount(count || undefined);
    } catch {}
  }
  if (typeof document !== 'undefined') document.title = count ? `(${count}) ${baseTitle}` : baseTitle;
}

export function startNotifications(app: typeof App): () => void {
  let lastCount = -1;
  let idle = new Map<string, boolean>();
  let stopOs: (() => void) | null = null;
  let osDone = false;
  if (isTauri())
    void import('./os-send')
      .then((m) => {
        if (!osDone) stopOs = m.startOs(app);
      })
      .catch(() => {});
  const placeOf = placeIn(app);
  const titleOf = (n: Notice) => {
    const link = app.others.find((l) => l.key === n.host);
    return link ? t('hosts.onHost', { host: hostName(link.target), title: n.title }) : n.title;
  };
  const gate = notifyGate(
    (n, id) => app.notice({ id, kind: n.kind, title: titleOf(n), body: n.body || undefined, action: n.key ? { kind: 'line', key: n.key, host: n.host } : undefined, target: n.target ?? n.key ?? undefined, host: n.host, due: n.ask ? () => dueOn(app, n) : undefined }),
    (n) => dueOn(app, n),
    localStore(),
    Date.now,
    () => Math.min(MAX_COOLDOWN_S, Math.max(0, settings.notifyCooldown)) * 1000,
  );
  const total = () => needsInputCount(app.data) + app.others.reduce((n, l) => n + needsInputCount(l.data), 0);
  const badge = () => {
    const count = total();
    if (count !== lastCount) {
      lastCount = count;
      setBadge(count);
    }
  };
  const gates = new Map<string, Gate>();
  let stopped = false;
  app.onOther = (l, prev, next, e) => {
    badge();
    // Loaded with the hosts code, which a window with a background host has already loaded.
    void import('../host/host-ops').then((m) => !stopped && m.pushHost(app, gates, l, prev, next, e));
  };
  const unwatch = app.onChange((prev, next, e: DaemonEvent) => {
    if (e.type === 'sync') badge();
    if (prev.lines === next.lines && prev.terms === next.terms && prev.tasks === next.tasks && prev.acp === next.acp) return;
    const at = e?.at || e?.id || String(Date.now());
    const host = hostKey(app.conn.target);
    const now = idleWatch(app);
    for (const k of idleTransitions(idle, now)) {
      const name = k.startsWith('w:') ? app.ws.workspaces.find((w) => `w:${w.id}` === k)?.name : app.ws.groups.find((g) => `g:${g.id}` === k)?.name;
      gate.push({ kind: 'allIdle', key: null, title: t('notify.allIdle', { name: name ?? '' }), body: '', target: k, host }, at);
    }
    idle = now;
    badge();
    for (const n of notificationsFor(prev, next, prefsOf(settings), placeOf)) gate.push({ ...n, host }, at);
  });
  return () => {
    unwatch();
    app.onOther = null;
    stopped = true;
    for (const g of gates.values()) g.stop();
    gate.stop();
    osDone = true;
    stopOs?.();
  };
}
