import { afterEach, describe, expect, it, vi } from 'vitest';
import { extensionsApi } from './api';
import { extensions, reloadExtensions } from './extensions.svelte';
import { DaemonError } from '../daemon/client';
import { MockDaemon } from '../daemon/mock';
import { app } from '../state.svelte';
import { runExtCommand } from './run';

const capture = () => {
  const calls: unknown[][] = [];
  return { calls, c: { request: async (...a: unknown[]) => void calls.push(a) } as never };
};

describe('extensions api', () => {
  it('spells every route and encodes ids', async () => {
    const { calls, c } = capture();
    const a = extensionsApi(c);
    await a.install('/home/me/my ext');
    await a.enable('a b', ['notify']);
    await a.disable('x');
    await a.remove('x');
    await a.log('x');
    await a.runCommand('x', 'do it');
    await a.render('x', 'p/q');
    await a.action('x', 'p', 'add', 1, { note: 'n' });
    expect(calls).toEqual([
      ['POST', '/v1/extensions/install', { path: '/home/me/my ext' }],
      ['POST', '/v1/extensions/a%20b/enable', { capabilities: ['notify'] }],
      ['POST', '/v1/extensions/x/disable'],
      ['DELETE', '/v1/extensions/x'],
      ['GET', '/v1/extensions/x/log'],
      ['POST', '/v1/extensions/x/commands/do%20it', {}],
      ['POST', '/v1/extensions/x/panels/p%2Fq/render', {}],
      ['POST', '/v1/extensions/x/panels/p/action', { action: 'add', value: 1, inputs: { note: 'n' } }],
    ]);
  });
});

describe('extension store', () => {
  afterEach(() => {
    extensions.list = [];
    vi.restoreAllMocks();
  });

  it('loads the list and derives the enabled ones', async () => {
    const m = new MockDaemon({ live: false, delayMs: 0 });
    await reloadExtensions(m);
    expect(extensions.list.map((e) => e.id)).toEqual(['hello']);
    expect(extensions.active).toEqual([]);
    await m.request('POST', '/v1/extensions/hello/enable');
    await reloadExtensions(m);
    expect(extensions.active.map((e) => e.id)).toEqual(['hello']);
  });

  it('empties the list without a client or when the daemon does not know extensions', async () => {
    extensions.list = [{ id: 'x', name: 'x', enabled: true, running: false }];
    await reloadExtensions(null);
    expect(extensions.list).toEqual([]);
    extensions.list = [{ id: 'x', name: 'x', enabled: true, running: false }];
    await reloadExtensions({ request: async () => Promise.reject(new DaemonError(404, 'no route')) });
    expect(extensions.list).toEqual([]);
  });

  it('keeps the list when a reload fails', async () => {
    extensions.list = [{ id: 'x', name: 'x', enabled: true, running: false }];
    await reloadExtensions({ request: async () => Promise.reject(new Error('unreachable')) });
    expect(extensions.active.map((e) => e.id)).toEqual(['x']);
  });

  it('drops the answer of a load that a newer request replaced', async () => {
    let release!: (v: unknown) => void;
    const a = { request: () => new Promise((r) => (release = r)) } as never;
    const b = { request: vi.fn(async () => [{ id: 'new', name: 'new', enabled: true, running: false }]) } as never;
    const first = reloadExtensions(a);
    const second = reloadExtensions(b);
    release([{ id: 'old', name: 'old', enabled: true, running: false }]);
    await Promise.all([first, second]);
    expect(extensions.list.map((e) => e.id)).toEqual(['new']);
  });

  it('keeps the list empty when the host is reset while a load is running', async () => {
    let release!: (v: unknown) => void;
    const a = { request: () => new Promise((r) => (release = r)) } as never;
    const first = reloadExtensions(a);
    void reloadExtensions(null);
    release([{ id: 'old', name: 'old', enabled: true, running: false }]);
    await first;
    expect(extensions.list).toEqual([]);
  });

  it('runs a contributed command through the connected client and says it is done', async () => {
    const m = new MockDaemon({ live: false, delayMs: 0 });
    await m.request('POST', '/v1/extensions/hello/enable');
    vi.spyOn(app, 'requireClient').mockReturnValue(m);
    const notify = vi.spyOn(app, 'notify').mockImplementation(() => {});
    await runExtCommand('hello', 'greet', 'Say hello');
    expect(notify).toHaveBeenCalledWith('Say hello done');
  });

  it('lets the error of a command reach the caller', async () => {
    const m = new MockDaemon({ live: false, delayMs: 0 });
    vi.spyOn(app, 'requireClient').mockReturnValue(m);
    await expect(runExtCommand('hello', 'greet', 'x')).rejects.toMatchObject({ status: 409 });
  });
});
