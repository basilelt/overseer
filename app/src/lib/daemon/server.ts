import { t } from '../i18n.svelte';
import type { ConnState, DaemonEvent, ServerUpdate, Term, Version } from '../types';

export interface ServerBanner {
  text: string;
  id: string;
  version: string;
  running: string;
  restart: boolean;
  reason: string;
}

export function serverText(u: ServerUpdate): string {
  const n = u.turns ?? 0;
  if (u.waiting) return t(n === 1 ? 'server.updateWaitingOne' : 'server.updateWaiting', { version: u.installed, n });
  const base = t(u.terms === 0 ? 'server.updateIdle' : u.terms === 1 ? 'server.updateOne' : 'server.update', { version: u.installed, n: u.terms });
  return n ? `${base} · ${t(n === 1 ? 'server.turnsOne' : 'server.turns', { n })}` : base;
}

export function serverBanner(conn: ConnState, dismissed: string | null = null): ServerBanner | null {
  const u = conn.server;
  if (conn.phase !== 'connected' || !u) return null;
  const id = `${conn.target.kind}:${conn.target.host ?? ''}:${u.running}:${u.installed}${u.waiting ? ':waiting' : ''}`;
  if (dismissed === id) return null;
  return { text: serverText(u), id, version: u.installed, running: u.running, restart: !u.waiting, reason: u.reason };
}

export function connAfter(conn: ConnState, e: DaemonEvent, terms: Term[]): ConnState {
  if (e.type === 'daemon.upgraded') return { ...conn, version: String(e.data?.to ?? '') || conn.version, server: undefined };
  if (e.type !== 'daemon.upgrade_failed' || !conn.server?.waiting) return conn;
  return { ...conn, server: { ...conn.server, waiting: false, turns: 0, terms: terms.filter((x) => !x.exited).length, reason: String(e.data?.error ?? '') } };
}

const RETRY_MS = [1000, 5000];

export async function connNow(conn: ConnState, version: () => Promise<Version>, terms: Term[]): Promise<ConnState> {
  if (!conn.server?.waiting) return conn;
  let v = await version().catch(() => null);
  for (const ms of RETRY_MS) {
    if (v) break;
    await new Promise((r) => setTimeout(r, ms));
    v = await version().catch(() => null);
  }
  if (!v || v.upgrading !== false) return conn;
  const done = v.version !== conn.server.running;
  return connAfter(conn, { id: '', type: done ? 'daemon.upgraded' : 'daemon.upgrade_failed', at: '', data: { to: v.version } }, terms);
}
