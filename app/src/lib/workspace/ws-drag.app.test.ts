import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Folder, Workspace } from '../types';
import { Optimistic } from '../optimistic';

const fake = vi.hoisted(() => ({
  app: {
    ws: { workspaces: [] as unknown[], folders: [] as unknown[], groups: [] },
    wsPersistent: true,
    here: () => () => true,
    sidebarMode: 'workspaces',
    workspaceId: 'w1',
    items: [] as unknown[],
    edits: {} as unknown,
    api: { patchFolder: async (_id: string, _p: unknown): Promise<unknown> => ({}) },
    notify: vi.fn(),
    patchWorkspace: vi.fn(async () => {}),
    moveToWorkspace: vi.fn(async () => {}),
    canMoveToWorkspace: vi.fn(() => true),
  },
}));

vi.mock('../state.svelte', () => ({ app: fake.app }));

const folder = (id: string, rank: number): Folder => ({ id, name: id, rank, parentId: null, collapsed: false }) as Folder;
const ws = (id: string, tabs: string[] = []): Workspace => ({ id, name: id, rank: 1, pinned: false, archived: false, folderId: null, tabs }) as Workspace;
const ev = (x: number, y: number) => ({ button: 0, clientX: x, clientY: y }) as PointerEvent;
const el = (dataset: Record<string, string>) => {
  const e = { dataset, getBoundingClientRect: () => ({ top: 0, height: 100, left: 0, width: 100 }), closest: () => e };
  return e as unknown as Element;
};

async function load() {
  vi.resetModules();
  const mod = await import('./ws-drag.svelte');
  const workspace = await import('./workspace.svelte');
  return { WsDrag: mod.WsDrag, workspace };
}

beforeEach(() => {
  const list = () => fake.app.ws as unknown as { folders: Folder[] };
  fake.app.edits = { folders: new Optimistic<Folder>(() => list().folders, (folders) => (fake.app.ws = { ...fake.app.ws, folders } as never)) };
  vi.useFakeTimers();
  fake.app.ws = { workspaces: [ws('w1', ['a', 'b']), ws('w2', ['t1', 't2', 't3'])], folders: [folder('x', 1), folder('y', 2)], groups: [] };
  fake.app.items = [{ key: 't1' }, { key: 't2' }, { key: 't3' }];
  fake.app.notify.mockReset();
  fake.app.patchWorkspace.mockClear();
  fake.app.moveToWorkspace.mockClear();
  fake.app.canMoveToWorkspace.mockReset().mockReturnValue(true);
  fake.app.sidebarMode = 'workspaces';
  fake.app.api.patchFolder = async () => ({});
  vi.stubGlobal('document', { elementFromPoint: vi.fn() });
});
afterEach(() => vi.useRealTimers());

async function drag(kind: 'workspace' | 'folder' | 'session', id: string, under: Element, zone?: string) {
  const { WsDrag, workspace } = await load();
  const d = new WsDrag();
  (document.elementFromPoint as ReturnType<typeof vi.fn>).mockReturnValue(under);
  d.start(ev(0, 0), kind, id, zone);
  d.move(ev(0, 80));
  await d.end();
  return { d, workspace };
}

describe('WsDrag with the app deps', () => {
  it('moves a session into another workspace through the app', async () => {
    await drag('session', 't1', el({ drop: 'workspace', id: 'w2' }), 'w1');
    expect(fake.app.moveToWorkspace).toHaveBeenCalledWith('t1', 'w2');
  });

  it('does not move a session the app says cannot move', async () => {
    fake.app.canMoveToWorkspace.mockReturnValue(false);
    await drag('session', 't1', el({ drop: 'workspace', id: 'w2' }), 'w1');
    expect(fake.app.moveToWorkspace).not.toHaveBeenCalled();
  });

  it('patches a dragged workspace through the app', async () => {
    await drag('workspace', 'w1', el({ drop: 'workspace', id: 'w2' }));
    expect(fake.app.patchWorkspace).toHaveBeenCalledWith('w1', expect.objectContaining({ rank: expect.any(Number) }));
  });

  it('reorders the tabs of the open workspace in the live layout', async () => {
    const { workspace } = await load();
    workspace.workspace.layout = { panes: [{ tabs: ['a', 'b', 'c'], active: 'a' }], split: 'h' } as never;
    const { WsDrag } = await import('./ws-drag.svelte');
    const d = new WsDrag();
    (document.elementFromPoint as ReturnType<typeof vi.fn>).mockReturnValue(el({ drop: 'session', id: 'c', zone: 'w1' }));
    d.start(ev(0, 0), 'session', 'a', 'w1');
    d.move(ev(0, 80));
    await d.end();
    expect(workspace.workspace.layout.panes[0].tabs).toEqual(['b', 'c', 'a']);
  });

  it('reorders the saved tabs of another workspace and patches it', async () => {
    fake.app.sidebarMode = 'sessions';
    await drag('session', 't1', el({ drop: 'session', id: 't3', zone: 'w2' }), 'w2');
    expect(fake.app.patchWorkspace).toHaveBeenCalledWith('w2', { tabs: ['t2', 't3', 't1'] });
  });

  it('does nothing for a zone with no workspace', async () => {
    fake.app.sidebarMode = 'sessions';
    await drag('session', 't1', el({ drop: 'session', id: 't3', zone: 'ghost' }), 'ghost');
    expect(fake.app.patchWorkspace).not.toHaveBeenCalled();
  });

  it('updates a folder at once and keeps the server answer', async () => {
    fake.app.api.patchFolder = async (id, patch) => ({ ...folder(id, 1), ...(patch as object), name: 'saved' });
    await drag('folder', 'x', el({ drop: 'folder', id: 'y' }));
    const f = (fake.app.ws.folders as Folder[]).find((x) => x.id === 'x');
    expect(f?.name).toBe('saved');
  });

  it('rolls the folder back and tells the user when the daemon refuses', async () => {
    const before = fake.app.ws;
    fake.app.api.patchFolder = async () => {
      throw new Error('daemon down');
    };
    await drag('folder', 'x', el({ drop: 'folder', id: 'y' }));
    expect(fake.app.ws).toEqual(before);
    expect(fake.app.notify).toHaveBeenCalledWith('daemon down', 'error');
  });

  it('keeps what else changed while a refused folder move was under way', async () => {
    fake.app.api.patchFolder = async () => {
      const ws = fake.app.ws as unknown as { folders: Folder[]; workspaces: Workspace[] };
      fake.app.ws = { ...ws, folders: [{ ...folder('x', 1), name: 'renamed' }, folder('y', 2)], workspaces: [...ws.workspaces, { id: 'new' }] } as never;
      throw new Error('daemon down');
    };
    const rank = (fake.app.ws.folders as Folder[]).find((f) => f.id === 'x')!.rank;
    await drag('folder', 'x', el({ drop: 'folder', id: 'y' }));
    expect((fake.app.ws.folders as Folder[]).find((f) => f.id === 'x')).toMatchObject({ name: 'renamed', rank, parentId: null });
    expect((fake.app.ws.workspaces as Workspace[]).some((w) => w.id === 'new')).toBe(true);
  });

  it('tells the user why a folder dropped onto its own sub-folder is refused', async () => {
    fake.app.ws.folders = [folder('x', 1), { ...folder('y', 2), parentId: 'x' }];
    await drag('folder', 'x', el({ drop: 'folder', id: 'y' }));
    expect(fake.app.notify).toHaveBeenCalledWith(expect.any(String), 'error');
  });
});
