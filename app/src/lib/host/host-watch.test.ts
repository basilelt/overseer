import { afterEach, describe, expect, it, vi } from 'vitest';
import { DaemonError } from '../daemon/client';
import { HostLink } from './host-link.svelte';
import { itemsOf } from './host-items';
import { load, watch } from './host-watch';
import { MockDaemon } from '../daemon/mock';
import type { ConnState, HostTarget } from '../types';

const prod: HostTarget = { kind: 'ssh', host: 'prod', label: 'prod' };

class Daemon extends MockDaemon {
  override async connect(target: HostTarget, onState: (s: ConnState) => void) {
    onState({ phase: 'connected', target });
  }
}

let link: HostLink | null = null;
afterEach(async () => {
  await link?.close();
  link = null;
});

const make = async () => {
  const d = new Daemon({ live: false, delayMs: 0 });
  link = new HostLink(prod, d);
  await link.connect();
  return { d, link };
};

describe('host-watch', () => {
  it('lists nothing and listens to nothing until watched', async () => {
    const { d, link } = await make();
    const sub = vi.spyOn(d, 'subscribe');
    expect(itemsOf(link).items).toEqual([]);
    expect(sub).not.toHaveBeenCalled();
  });

  it('loads its sessions and workspaces when watched, then follows its events', async () => {
    const { d, link } = await make();
    watch(link);
    watch(link);
    await vi.waitFor(() => expect(itemsOf(link).items.length).toBeGreaterThan(0));
    expect(link.ws.workspaces.length).toBeGreaterThan(0);
    const first = link.data.lines[0];
    const changes: string[] = [];
    link.onChange = (_l, _p, next) => changes.push(next.lines.find((l) => l.line.id === first.line.id)?.local?.title ?? '');
    d.emit('line.updated', { ...first, local: { ...first.local, title: 'renamed' } });
    expect(changes).toEqual(['renamed']);
    expect(itemsOf(link).itemWs).toBeInstanceOf(Map);
  });

  it('shows the ACP sessions that wait on that host and tells the app about them', async () => {
    const { d, link } = await make();
    const s = await d.request<{ id: string }>('POST', '/v1/acp/sessions', { agent: 'goose', cwd: '/work', text: 'perm' });
    await vi.waitFor(async () => expect(await d.request('GET', '/v1/acp/sessions?live=1')).toMatchObject([{ needsInput: true }]));
    const seen: [boolean, number | undefined][] = [];
    link.onChange = (_l, prev, next) => void seen.push([prev.acp === undefined, next.acp?.length]);
    watch(link);
    await vi.waitFor(() => expect(itemsOf(link).items.map((i) => i.key)).toContain(`acp:${s.id}`));
    expect(seen).toContainEqual([true, 1]);
    d.emit('acp.updated', { session: { id: s.id, agent: 'goose', cwd: '/work', state: 'ready', needsInput: false } });
    expect(itemsOf(link).items.map((i) => i.key)).not.toContain(`acp:${s.id}`);
  });

  it('keeps a request for an answer that arrives while a slower part of the same load is still running', async () => {
    const { d, link } = await make();
    watch(link);
    await vi.waitFor(() => expect(itemsOf(link).items.length).toBeGreaterThan(0));
    const real = d.request.bind(d);
    let go = () => {};
    const slow = new Promise<void>((r) => (go = r));
    const fetched = vi.fn();
    vi.spyOn(d, 'request').mockImplementation(async (m: string, p: string, b?: unknown) => {
      if (p === '/v1/projects') await slow;
      const v = await real(m as never, p, b);
      if (p.startsWith('/v1/acp/sessions')) fetched();
      return v as never;
    });
    const done = load(link);
    await vi.waitFor(() => expect(fetched).toHaveBeenCalled());
    const seen: number[] = [];
    link.onChange = (_l, _p, next) => void seen.push(next.acp?.length ?? 0);
    d.emit('acp.updated', { session: { id: 'ask', agent: 'goose', cwd: '/work', state: 'busy', needsInput: true } });
    go();
    await done;
    expect(itemsOf(link).items.map((i) => i.key)).toContain('acp:ask');
    expect(seen).toEqual([1, 1]);
  });

  it('finishes loading although a listener fails on it', async () => {
    const { link } = await make();
    const log = vi.spyOn(console, 'error').mockImplementation(() => {});
    link.onChange = () => {
      throw new Error('boom');
    };
    watch(link);
    await vi.waitFor(() => expect(link.ws.workspaces.length).toBeGreaterThan(0));
    expect(link.projects.length).toBeGreaterThan(0);
    expect(log).toHaveBeenCalled();
    log.mockRestore();
  });

  it('keeps a workspace that changed while a slower part of the same load is still running', async () => {
    const { d, link } = await make();
    watch(link);
    await vi.waitFor(() => expect(link.ws.workspaces.length).toBeGreaterThan(1));
    const [first, second] = link.ws.workspaces;
    const real = d.request.bind(d);
    let go = () => {};
    const slow = new Promise<void>((r) => (go = r));
    const fetched = vi.fn();
    vi.spyOn(d, 'request').mockImplementation(async (m: string, p: string, b?: unknown) => {
      if (p === '/v1/projects') await slow;
      const v = structuredClone(await real(m as never, p, b));
      if (p.startsWith('/v1/workspaces')) fetched();
      return v as never;
    });
    const done = load(link);
    await vi.waitFor(() => expect(fetched).toHaveBeenCalled());
    d.emit('workspace.updated', { workspace: { ...first, name: 'renamed meanwhile' } });
    d.emit('workspace.deleted', { id: second.id });
    go();
    await done;
    expect(link.ws.workspaces.find((w) => w.id === first.id)?.name).toBe('renamed meanwhile');
    expect(link.ws.workspaces.some((w) => w.id === second.id)).toBe(false);
  });

  it('keeps a project added while a slower part of the same load is still running', async () => {
    const { d, link } = await make();
    watch(link);
    await vi.waitFor(() => expect(link.projects.length).toBeGreaterThan(0));
    const real = d.request.bind(d);
    let go = () => {};
    const slow = new Promise<void>((r) => (go = r));
    const fetched = vi.fn();
    vi.spyOn(d, 'request').mockImplementation(async (m: string, p: string, b?: unknown) => {
      if (p.startsWith('/v1/tasks')) await slow;
      const v = await real(m as never, p, b);
      if (p === '/v1/projects') fetched();
      return v as never;
    });
    const done = load(link);
    await vi.waitFor(() => expect(fetched).toHaveBeenCalled());
    d.emit('project.added', { project: { path: '/srv/new', name: 'new' } });
    go();
    await done;
    expect(link.projects.map((p) => p.path)).toContain('/srv/new');
  });

  it('loads again when the daemon was updated', async () => {
    const { d, link } = await make();
    watch(link);
    await vi.waitFor(() => expect(itemsOf(link).items.length).toBeGreaterThan(0));
    const req = vi.spyOn(d, 'request');
    d.emit('daemon.upgraded', { from: '1', to: '2', epoch: 1 });
    await vi.waitFor(() => expect(req.mock.calls.some(([, p]) => p === '/v1/lines')).toBe(true));
  });

  it('drops the waiting banner of a host in the background when its update is done or given up', async () => {
    const { d, link } = await make();
    watch(link);
    const server = { running: '1.0.0', installed: '1.1.0', terms: 0, turns: 1, waiting: true, reason: '' };
    link.conn = { ...link.conn, server };
    d.emit('daemon.upgrade_failed', { error: 'gone' });
    expect(link.conn.server).toMatchObject({ waiting: false, turns: 0, reason: 'gone' });
    link.conn = { ...link.conn, server };
    d.emit('daemon.upgraded', { from: '1.0.0', to: '1.1.0', epoch: 1 });
    expect(link.conn).toMatchObject({ version: '1.1.0' });
    expect(link.conn.server).toBeUndefined();
  });

  it('drops the waiting banner of a host whose update ended before it was watched', async () => {
    const { d, link } = await make();
    const request = d.request.bind(d);
    vi.spyOn(d, 'request').mockImplementation(((m: string, p: string, b?: unknown) => (p === '/v1/version' ? Promise.resolve({ version: '1.1.0', upgrading: false }) : request(m, p, b))) as typeof d.request);
    link.conn = { ...link.conn, server: { running: '1.0.0', installed: '1.1.0', terms: 0, turns: 1, waiting: true, reason: '' } };
    watch(link);
    await vi.waitFor(() => expect(link.conn.server).toBeUndefined());
  });

  it('starts from the snapshot the app showed, without its activity', async () => {
    const { link } = await make();
    link.ready = false;
    watch(link, { data: { lines: [], terms: [], tasks: [], activity: { a: {} as never } }, ws: { workspaces: [], folders: [], groups: [] }, projects: [{ path: '/p', name: 'p' } as never] });
    expect(link.data.activity).toEqual({});
    expect(link.projects).toHaveLength(1);
  });

  it('reloads after a reconnect while watched', async () => {
    const { d, link } = await make();
    watch(link);
    await vi.waitFor(() => expect(itemsOf(link).items.length).toBeGreaterThan(0));
    const req = vi.spyOn(d, 'request');
    link.onState({ phase: 'reconnecting', target: prod, attempt: 1 });
    link.onState({ phase: 'connected', target: prod });
    await vi.waitFor(() => expect(req.mock.calls.some(([, p]) => String(p).startsWith('/v1/lines'))).toBe(true));
  });

  it('keeps what it had when a load fails, and treats a daemon without workspaces as none', async () => {
    const { d, link } = await make();
    watch(link);
    await vi.waitFor(() => expect(itemsOf(link).items.length).toBeGreaterThan(0));
    const before = link.data.lines;
    vi.spyOn(d, 'request').mockImplementation(async (_m, path) => {
      if (String(path).startsWith('/v1/workspaces')) throw new DaemonError(404, 'nope');
      throw new DaemonError(500, 'down');
    });
    await load(link);
    expect(link.data.lines).toBe(before);
    expect(link.ws.workspaces).toEqual([]);
  });

  it('applies workspace and project events to its own lists, once', async () => {
    const { d, link } = await make();
    watch(link);
    await vi.waitFor(() => expect(link.ws.workspaces.length).toBeGreaterThan(0));
    const before = link.projects.length;
    d.emit('project.added', { project: { path: '/new', name: 'new' } });
    d.emit('project.added', { project: { path: '/new', name: 'new' } });
    expect(link.projects.length).toBe(before + 1);
  });

  it('stops following once unwatched', async () => {
    const { d, link } = await make();
    watch(link);
    await vi.waitFor(() => expect(itemsOf(link).items.length).toBeGreaterThan(0));
    link.unwatch();
    const before = link.data;
    d.emit('line.updated', { ...before.lines[0], local: { ...before.lines[0].local, title: 'later' } });
    expect(link.data).toBe(before);
    expect(itemsOf(link).items).toEqual([]);
  });
});
