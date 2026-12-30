import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { DaemonError, setClient } from '../daemon/client';
import { MockDaemon } from '../daemon/mock';
import { hooks, loadHooks } from '../hooks.svelte';
import { lid, loadLid, setLid } from '../lifecycle/lid.svelte';
import { lifecycle, loadLifecycle, patchLifecycle } from '../lifecycle/lifecycle.svelte';
import { setPresence } from '../presence';
import { reviewCounts } from '../review/counts.svelte';
import { pushAutoConcurrency } from '../settings/auto-concurrency';
import { saveSettings, settings } from '../settings/settings.svelte';
import { app } from '../state.svelte';
import { loadSwitchboard, switchboard } from '../switchboard.svelte';
import type { ConnState, HostTarget } from '../types';
import { applyUninstall, planUninstall, resetUninstall, uninstall } from '../uninstall.svelte';

class Daemon extends MockDaemon {
  calls: string[] = [];
  override: Record<string, (body: unknown) => unknown> = {};

  override async connect(target: HostTarget, onState: (s: ConnState) => void): Promise<void> {
    onState({ phase: 'connected', target });
  }

  override async request<T>(method: string, path: string, body?: unknown): Promise<T> {
    const key = `${method} ${path.split('?')[0]}`;
    this.calls.push(key);
    const fn = this.override[key];
    return fn ? ((await fn(body)) as T) : super.request<T>(method, path, body);
  }
}

const A: HostTarget = { kind: 'local', label: 'Local' };
const B: HostTarget = { kind: 'ssh', host: 'box', label: 'box' };

let first: Daemon;
let second: Daemon;

const open = async (d: Daemon, target: HostTarget) => {
  setClient(d);
  app.client = d;
  await app.connect(target);
};

/** Holds the answer to `key` on the first host; the result lets it go, with a value or an error. */
function hold(key: string) {
  let settle!: (v: unknown) => void;
  const answer = new Promise((r) => (settle = r));
  first.override[key] = () =>
    answer.then((v) => {
      if (v instanceof Error) throw v;
      return v;
    });
  return settle;
}

const LOADS: [string, string, { status: unknown; host: string | null }, () => Promise<unknown>][] = [
  ['hooks', 'GET /v1/hooks/status', hooks, () => loadHooks(true)],
  ['lifecycle', 'GET /v1/lifecycle', lifecycle, () => loadLifecycle(true)],
  ['switchboard', 'GET /v1/import/switchboard', switchboard, () => loadSwitchboard(true)],
];

beforeEach(async () => {
  for (const s of [hooks, lifecycle, lid, switchboard]) Object.assign(s, { status: null, host: null, busy: false });
  first = new Daemon({ live: false, delayMs: 0 });
  second = new Daemon({ live: false, delayMs: 0 });
  await open(first, A);
  vi.spyOn(app, 'notify').mockImplementation(() => {});
});

afterEach(async () => {
  vi.useRealTimers();
  vi.restoreAllMocks();
  resetUninstall();
  setPresence({ visible: true });
  await app.disconnect();
  settings.explicitlyDisconnected = false;
  settings.extraProjects = [];
});

describe('an answer of the previous host that comes after the switch', () => {
  it.each(LOADS)('does not replace the %s status, whether it is an answer or a failure', async (_, key, store, load) => {
    for (const late of [{ late: true }, new Error('gone')]) {
      const settle = hold(key);
      const pending = load();
      second.override[key] = () => ({ mine: true });
      await open(second, B);
      await load();
      settle(late);
      await pending;
      expect(store.status).toEqual({ mine: true });
      expect(store.host).toBe('ssh:box');
      await open(first, A);
    }
  });

  it.each(LOADS)('is not shown as the %s status while the new host is asked', async (_, key, store, load) => {
    first.override[key] = () => ({ old: true });
    await load();
    second.override[key] = () => new Promise(() => {});
    await open(second, B);
    void load();
    expect(store.status).toBeNull();
  });

  it('does not replace the lid status', async () => {
    const read = hold('GET /v1/power/lid');
    const written = hold('PUT /v1/power/lid');
    const pending = loadLid(true);
    const change = setLid({ checked: true } as HTMLInputElement);
    await open(second, B);
    lid.status = null;
    read({ late: true });
    written({ late: true });
    await Promise.all([pending, change]);
    expect(lid.status).toBeNull();
  });

  it('does not replace the lifecycle after a change', async () => {
    const settle = hold('PATCH /v1/lifecycle');
    const change = patchLifecycle({ autostart: true });
    await open(second, B);
    lifecycle.status = null;
    settle({ autostart: {} });
    await change;
    expect(lifecycle.status).toBeNull();
  });

  it('does not replace the profiles, loaded or saved', async () => {
    const loaded = hold('GET /v1/profiles');
    const saved = hold('PUT /v1/profiles');
    const pending = [app.loadProfiles(), app.saveProfiles({})];
    await open(second, B);
    await vi.waitFor(() => expect(app.profiles).toBeTruthy());
    const mine = $state.snapshot(app.profiles);
    loaded({ late: true });
    saved({ late: true });
    await Promise.all(pending);
    expect($state.snapshot(app.profiles)).toEqual(mine);
  });

  it('does not add its projects, workspaces, terminals or review threads', async () => {
    const projects = hold('GET /v1/projects');
    const resumed = hold('POST /v1/lines/ln_01/resume');
    const threads = hold('GET /v1/review/comments');
    app.onEvent({ id: 'e1', type: 'task.created', at: '', data: { project: '/late' } });
    const line = app.items.find((i) => i.lineId)!;
    first.override[`POST /v1/lines/${line.lineId}/resume`] = first.override['POST /v1/lines/ln_01/resume'];
    const resume = app.resumeLine({ ...line, termId: undefined } as typeof line);
    reviewCounts.ensure();
    const ws = hold('GET /v1/workspaces');
    const reload = app.reloadWs();
    await open(second, B);
    const before = { projects: app.projects, ws: app.ws, terms: app.data.terms.length };
    projects([{ path: '/late', name: 'late' }]);
    ws({ workspaces: [], folders: [], groups: [] });
    resumed({ id: 'late', argv: [] });
    threads([{ id: 'late', worktree: '/late', status: 'sent' }]);
    await reload;
    expect(await resume).toBeNull();
    expect(app.projects).toEqual(before.projects);
    expect(app.ws).toEqual(before.ws);
    expect(app.data.terms).toHaveLength(before.terms);
    expect(JSON.stringify(reviewCounts.byWorktree)).not.toContain('/late');
  });

  it('asks again for the review threads when the same client opens another host', async () => {
    let answers = 0;
    first.override['GET /v1/review/comments'] = () => [{ id: `t${++answers}`, worktree: `/host${answers}`, status: 'sent' }];
    reviewCounts.ensure();
    await vi.waitFor(() => expect(reviewCounts.byWorktree).toEqual({ '/host1': 1 }));
    const settle = hold('GET /v1/review/comments');
    await open(first, B);
    reviewCounts.ensure();
    expect(reviewCounts.byWorktree).toEqual({});
    first.override['GET /v1/review/comments'] = () => [{ id: 't2', worktree: '/host2', status: 'sent' }];
    await open(first, A);
    reviewCounts.ensure();
    settle([{ id: 'late', worktree: '/late', status: 'sent' }]);
    await vi.waitFor(() => expect(reviewCounts.byWorktree).toEqual({ '/host2': 1 }));
  });

  it('does not add its workspace after a change, done or refused', async () => {
    for (const late of [{ id: 'late', name: 'late' }, new Error('gone')]) {
      const w = app.ws.workspaces[0];
      const settle = hold(`PATCH /v1/workspaces/${encodeURIComponent(w.id)}`);
      const change = app.patchWorkspace(w.id, { name: 'new' });
      await open(second, B);
      app.ws = { ...app.ws, workspaces: [] };
      settle(late);
      await change;
      expect(app.ws.workspaces).toEqual([]);
      await open(first, A);
    }
  });

  it('is not kept as a status while the new host still connects', async () => {
    first.override['GET /v1/lifecycle'] = () => ({ old: true });
    await loadLifecycle();
    app.connected = false;
    app.conn = { phase: 'connecting', target: B };
    await loadLifecycle(true);
    expect(lifecycle.status).toBeNull();
  });

  it('does not replace the parallel task limit', async () => {
    const settle = hold('PUT /v1/tasks/auto-concurrency');
    const push = pushAutoConcurrency(app.api, 9, app.here());
    await open(second, B);
    saveSettings({ autoConcurrency: 3 });
    settle({ value: 9 });
    await push;
    expect(settings.autoConcurrency).toBe(3);
  });

  it('does not add its new sessions, folders and projects', async () => {
    const term = hold('POST /v1/terms');
    const project = hold('POST /v1/projects');
    settings.extraProjects = [{ path: '/late', name: 'late' }];
    const legacy = app.refresh();
    const session = app.newSession('shell');
    await vi.waitFor(() => expect(first.calls).toContain('POST /v1/projects'));
    await open(second, B);
    const terms = app.data.terms.length;
    term({ id: 'late', argv: [] });
    project({ path: '/late', name: 'late' });
    await session;
    await legacy;
    await vi.waitFor(() => expect(settings.extraProjects).toEqual([]));
    expect(app.data.terms).toHaveLength(terms);
    expect(app.projects.some((p) => p.path === '/late')).toBe(false);
    expect(second.calls).not.toContain('POST /v1/projects');
  });

  it('never uninstalls a host whose plan was not shown', async () => {
    await planUninstall();
    expect(uninstall.phase).toBe('confirm');
    await open(second, B);
    second.calls = [];
    await applyUninstall();
    expect(uninstall.phase).toBe('confirm');
    expect(second.calls).toHaveLength(1);
    expect(uninstall.target).toEqual(B);
    expect(app.connected).toBe(true);
  });
});

describe('a refresh with a request that failed', () => {
  it('is tried again until everything is there, without a reconnect', async () => {
    vi.useFakeTimers();
    for (const path of ['lines', 'terms', 'tasks', 'projects']) {
      const d = new Daemon({ live: false, delayMs: 0 });
      let left = 2;
      d.override[`GET /v1/${path}`] = () => {
        if (left-- > 0) throw new DaemonError(500, 'busy');
        delete d.override[`GET /v1/${path}`];
        return d.request('GET', `/v1/${path}`);
      };
      await open(d, B);
      expect(left).toBe(1);
      await vi.advanceTimersByTimeAsync(1000);
      expect(left).toBe(0);
      await vi.advanceTimersByTimeAsync(2000);
      expect(d.override).toEqual({});
      expect(app.synced).toBe(true);
      d.calls = [];
      await vi.advanceTimersByTimeAsync(300_000);
      expect(d.calls.filter((c) => c === `GET /v1/${path}`)).toEqual([]);
    }
  });

  it('backs off, and stops once the host is left or its link is down', async () => {
    vi.useFakeTimers();
    second.override['GET /v1/lines'] = () => {
      throw new DaemonError(0, 'down');
    };
    await open(second, B);
    const tries = () => second.calls.filter((c) => c === 'GET /v1/lines').length;
    await vi.advanceTimersByTimeAsync(600_000);
    expect(tries()).toBeGreaterThan(5);
    expect(tries()).toBeLessThan(20);
    const at = tries();
    app.conn = { ...app.conn, phase: 'reconnecting' };
    await vi.advanceTimersByTimeAsync(600_000);
    expect(tries()).toBe(at);
    app.conn = { ...app.conn, phase: 'connected' };
    await app.refresh();
    await app.disconnect();
    const left = tries();
    await vi.advanceTimersByTimeAsync(600_000);
    expect(tries()).toBe(left);
  });

  it('waits while the window is hidden', async () => {
    vi.useFakeTimers();
    second.override['GET /v1/lines'] = () => {
      throw new DaemonError(500, 'busy');
    };
    await open(second, B);
    setPresence({ visible: false });
    second.calls = [];
    await vi.advanceTimersByTimeAsync(600_000);
    expect(second.calls).toEqual([]);
    for (let i = 0; i < 3; i++) {
      await app.refresh();
      await vi.advanceTimersByTimeAsync(600_000);
    }
    second.calls = [];
    setPresence({ visible: true });
    await vi.advanceTimersByTimeAsync(0);
    expect(second.calls.filter((c) => c === 'GET /v1/lines')).toHaveLength(1);
  });

  it('is not tried again for a route an older daemon does not have', async () => {
    vi.useFakeTimers();
    second.override['GET /v1/tasks'] = () => {
      throw new DaemonError(404, 'no route');
    };
    await open(second, B);
    second.calls = [];
    await vi.advanceTimersByTimeAsync(300_000);
    expect(second.calls.filter((c) => c === 'GET /v1/tasks')).toEqual([]);
  });
});
