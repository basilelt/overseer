import { api } from '../daemon/api';
import { connAfter, connNow } from '../daemon/server';
import type { HostLink } from './host-link.svelte';
import { applyEvent, mergeFetched, touchedKey, type Snapshot, type Touched } from '../reduce';
import type { DaemonEvent, Project } from '../types';
import { applyWsEvent, EMPTY_WS, fetchWs, mergeFetchedWs, type WsData } from '../workspace/workspaces';

export function watch(link: HostLink, seed?: { data: Snapshot; ws: WsData; projects: Project[] }) {
  if (link.watching) return;
  if (seed) {
    link.data = { ...seed.data, activity: {} };
    link.ws = seed.ws;
    link.projects = seed.projects;
  }
  link.watching = true;
  link.reload = () => void load(link);
  link.off = link.client.subscribe(
    (e) => onEvent(link, e),
    (events) => events.forEach((e) => onEvent(link, e)),
  );
  void load(link);
}

export function onEvent(link: HostLink, e: DaemonEvent) {
  const l = loads.get(link);
  const key = l?.busy ? touchedKey(e) : null;
  if (l && key) l.touched.set(key, ++l.events);
  if (/^(workspace|folder|group|project)\./.test(e.type)) {
    if (e.data?.project) {
      const p = e.data.project as Project;
      if (!link.projects.some((x) => x.path === p.path)) link.projects = [...link.projects, p];
    } else link.ws = applyWsEvent(link.ws, e);
    return;
  }
  if (e.type === 'daemon.upgraded' || e.type === 'daemon.upgrade_failed') {
    link.conn = connAfter(link.conn, e, link.data.terms);
    if (e.type === 'daemon.upgraded') void load(link);
    return;
  }
  const prev = link.data;
  const next = applyEvent(prev, e);
  if (next === prev) return;
  link.data = next;
  link.onChange?.(link, prev, next, e);
}

interface Load {
  seq: number;
  busy: boolean;
  events: number;
  touched: Touched;
}

const loads = new WeakMap<HostLink, Load>();

export async function load(link: HostLink) {
  if (!link.ready || !link.watching) return;
  const l: Load = loads.get(link) ?? { seq: 0, busy: false, events: 0, touched: new Map() };
  loads.set(link, l);
  const seq = ++l.seq;
  const since = l.events;
  l.busy = true;
  const a = api(link.client);
  const ws = async (): Promise<WsData | null> => {
    try {
      return (await fetchWs(a)) ?? EMPTY_WS;
    } catch {
      return null;
    }
  };
  const [lines, terms, tasks, projects, w, acp] = await Promise.all([a.lines().catch(() => null), a.terms().catch(() => null), a.tasks().catch(() => null), a.projects().catch(() => null), ws(), a.acpLive().catch(() => null)]);
  if (seq !== l.seq) return;
  const { touched } = l;
  l.busy = false;
  l.touched = new Map();
  if (!link.watching) return;
  const before = link.data;
  link.data = {
    lines: lines ? mergeFetched(lines, before.lines, 'line', (x) => x.line.id, touched, since) : before.lines,
    terms: terms ? mergeFetched(terms, before.terms, 'term', (x) => x.id, touched, since) : before.terms,
    tasks: tasks ? mergeFetched(tasks, before.tasks, 'task', (x) => x.id, touched, since) : before.tasks,
    activity: {},
    acp: acp ? mergeFetched(acp, before.acp ?? [], 'acp', (x) => x.id, touched, since) : before.acp,
    host: lines ? link.key : before.host,
  };
  try {
    link.onChange?.(link, { ...link.data, acp: before.acp }, link.data, { id: '', type: 'sync', at: new Date().toISOString(), data: null });
  } catch (err) {
    console.error(err);
  }
  const conn = link.conn;
  if (conn.server?.waiting) void connNow(conn, a.version, link.data.terms).then((c) => void (link.conn === conn && (link.conn = c)));
  if (projects) link.projects = mergeFetched(projects, link.projects, 'project', (p) => p.path, touched, since);
  if (w) link.ws = mergeFetchedWs(w, link.ws, touched, since);
}
