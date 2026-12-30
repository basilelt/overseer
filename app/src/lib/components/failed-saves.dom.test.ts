import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount, type Component } from 'svelte';
import { app } from '../state.svelte';
import { FALLBACK_AGENTS } from '../agents';
import type { Folder, Group, Task, Workspace } from '../types';
import SpacesView from './sidebar/SpacesView.svelte';
import BroadcastDialog from './overlays/BroadcastDialog.svelte';
import FileViewer from './overlays/FileViewer.svelte';
import KanbanView from './kanban/KanbanView.svelte';
import TaskDetail from './kanban/TaskDetail.svelte';

const before = { connected: app.connected, ws: app.ws, data: app.data, client: app.client, overlayArg: app.overlayArg, agents: app.agents, projects: app.projects, broadcastTarget: app.broadcastTarget };
let comp: Record<string, unknown> | null = null;
let notify: ReturnType<typeof vi.spyOn>;

const api = (over: object) => vi.spyOn(app, 'api', 'get').mockReturnValue(over as typeof app.api);
const q = <T extends HTMLElement>(sel: string) => document.body.querySelector<T>(sel)!;
const show = (c: Component<never>, props: object = {}) => {
  comp = mount(c as unknown as Component<object>, { target: document.body, props });
  flushSync();
};

beforeEach(() => {
  notify = vi.spyOn(app, 'notify').mockImplementation(() => {});
});

afterEach(() => {
  if (comp) unmount(comp);
  comp = null;
  document.body.innerHTML = '';
  vi.restoreAllMocks();
  Object.assign(app, before);
});

describe('a change the daemon did not save', () => {
  it('puts a folder back and says why', async () => {
    api({ patchFolder: () => Promise.reject(new Error('disk full')) });
    app.connected = true;
    app.ws = { workspaces: [{ id: 'w', name: 'W', path: '/w', folderId: 'f', pinned: false, archived: false, auto: false, rank: 1, tabs: [], notifyIdle: false, createdAt: '', updatedAt: '' } as unknown as Workspace], folders: [{ id: 'f', name: 'Folder', parentId: null, rank: 1, collapsed: false, createdAt: '', updatedAt: '' } as Folder], groups: [] };
    show(SpacesView, { filter: '', showArchived: false });
    const row = [...document.body.querySelectorAll<HTMLElement>('button')].find((b) => b.textContent?.includes('Folder'))!;
    row.click();
    expect(app.ws.folders[0].collapsed).toBe(true);
    await vi.waitFor(() => expect(notify).toHaveBeenCalledWith('disk full', 'error'));
    expect(app.ws.folders[0].collapsed).toBe(false);
  });

  it('puts a queued card back in its column and keeps what an event changed', async () => {
    let fail!: (e: Error) => void;
    const patchTask = vi.fn(() => new Promise((_, r) => (fail = r)));
    api({ patchTask });
    app.connected = true;
    app.projects = [{ id: 'p', path: '/r', name: 'r' }] as never;
    app.data = { ...app.data, tasks: [{ id: 't', number: 1, title: 'card', prompt: 'do it', model: '', priority: 'medium', status: 'pending', project: '/r', agent: 'claude', rank: 1, createdAt: '2026-01-01T00:00:00Z', updatedAt: '2026-01-01T00:00:00Z' } as unknown as Task] };
    show(KanbanView);
    q('button.act[title*="uto"]').click();
    expect(patchTask).toHaveBeenCalledWith('t', { status: 'auto' });
    expect(app.data.tasks[0].status).toBe('auto');
    app.data = { ...app.data, tasks: [{ ...app.data.tasks[0], title: 'renamed' }] };
    fail(new Error('disk full'));
    await vi.waitFor(() => expect(notify).toHaveBeenCalledWith('disk full', 'error'));
    expect(app.data.tasks[0]).toMatchObject({ title: 'renamed', status: 'pending', updatedAt: '2026-01-01T00:00:00Z' });
  });

  it('unticks the notify box of a group', async () => {
    api({ patchGroup: () => Promise.reject(new Error('disk full')) });
    app.ws = { workspaces: [], folders: [], groups: [{ id: 'g', name: 'G', members: [], notifyIdle: false } as unknown as Group] };
    app.broadcastTarget = { kind: 'group', id: 'g' } as typeof app.broadcastTarget;
    show(BroadcastDialog, { onclose: () => {} });
    const box = [...document.body.querySelectorAll<HTMLInputElement>('.opt input[type=checkbox]')].at(-1)!;
    box.click();
    expect(box.checked).toBe(true);
    await vi.waitFor(() => expect(notify).toHaveBeenCalledWith('disk full', 'error'));
    await vi.waitFor(() => expect(box.checked).toBe(false));
  });

  it('keeps what else changed in a workspace meanwhile', async () => {
    let fail!: (e: Error) => void;
    api({ patchWorkspace: () => new Promise((_, r) => (fail = r)) });
    vi.spyOn(app, 'wsPersistent', 'get').mockReturnValue(true);
    const w = { id: 'w', name: 'old', pinned: false } as unknown as Workspace;
    app.ws = { workspaces: [w], folders: [], groups: [] };
    const done = app.patchWorkspace('w', { name: 'new' });
    app.ws = { ...app.ws, workspaces: [{ ...app.ws.workspaces[0], pinned: true }] };
    fail(new Error('disk full'));
    await done;
    expect(app.ws.workspaces[0]).toMatchObject({ name: 'old', pinned: true });
  });
});

describe('copying', () => {
  it('always goes through the client, which says why a copy failed', () => {
    const sources = import.meta.glob<string>('/src/**/*.{ts,svelte}', { query: '?raw', import: 'default', eager: true });
    const direct = Object.keys(sources).filter((f) => !f.endsWith('.test.ts') && sources[f].includes('navigator.clipboard.write'));
    expect(direct).toEqual(['/src/lib/web/daemon.ts']);
  });

  it('says when the path of a file could not be copied, and when it was', async () => {
    const copyText = vi.fn().mockRejectedValueOnce(new Error('no clipboard')).mockResolvedValue(undefined);
    app.client = { copyText, fetchBytes: async () => new Uint8Array() } as unknown as typeof app.client;
    show(FileViewer, { file: { path: '/r/a.txt', text: 'x' }, onclose: () => {} });
    const button = () => [...document.body.querySelectorAll<HTMLElement>('button')].find((b) => b.textContent === 'Copy path')!;
    button().click();
    await vi.waitFor(() => expect(notify).toHaveBeenCalledWith('no clipboard', 'error'));
    button().click();
    await vi.waitFor(() => expect(notify).toHaveBeenCalledTimes(2));
    expect(copyText).toHaveBeenCalledWith('/r/a.txt');
  });
});

describe('TaskDetail message box', () => {
  it('keeps what was typed while the message was being sent', async () => {
    let sent!: (m: unknown) => void;
    api({ taskMessages: async () => [], sendTaskMessage: () => new Promise((r) => (sent = r)) });
    app.data = { ...app.data, tasks: [{ id: 't1', number: 4, title: 'Fix it', description: '', status: 'in_progress', project: '/repo', agent: 'claude', model: '', effort: 'high', rank: 1, station: '', createdAt: '2026-11-19T08:00:00Z', updatedAt: '2026-11-19T08:00:00Z' } as Task] };
    app.overlayArg = 't1';
    app.agents = FALLBACK_AGENTS;
    app.projects = [{ path: '/repo', name: 'repo' }];
    show(TaskDetail, { onclose: () => {} });
    const box = q<HTMLTextAreaElement>('.compose textarea');
    const type = (v: string) => {
      box.value = v;
      box.dispatchEvent(new Event('input', { bubbles: true }));
      flushSync();
    };
    const m = (id: string, body: string) => ({ id, taskId: 't1', from: null, body, createdAt: '2026-11-19T08:00:00Z', delivered: true });
    type('first');
    q('.compose button').click();
    type('second');
    sent(m('m1', 'first'));
    await vi.waitFor(() => expect(document.body.querySelector('.msg')).not.toBeNull());
    expect(box.value).toBe('second');
    q('.compose button').click();
    sent(m('m2', 'second'));
    await vi.waitFor(() => expect(box.value).toBe(''));
  });
});
