import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { PortsState } from '../types';

const env = vi.hoisted(() => ({ tauri: false, external: vi.fn(async () => {}) }));

vi.mock('../platform', () => ({ isTauri: () => env.tauri }));
vi.mock('../browser', () => ({ nativeBrowser: { external: env.external } }));

const state = (over: Partial<PortsState>): PortsState => ({ remote: true, detected: [], forwards: [], ...over });
const fwd = (port: number) => ({ remotePort: port, localPort: port + 1000, termId: 't1', process: 'node' }) as never;

async function load() {
  vi.resetModules();
  const [mod, svelte] = await Promise.all([import('./ports.svelte'), import('svelte')]);
  return { ...mod, flushSync: svelte.flushSync };
}

function fakeApp(over: Record<string, unknown> = {}) {
  let watcher: ((s: PortsState) => void) | null = null;
  const stop = vi.fn();
  const client = {
    watchPorts: vi.fn((cb: (s: PortsState) => void) => {
      watcher = cb;
      return stop;
    }),
    configurePorts: vi.fn(async () => {}),
  };
  const app = {
    connected: true,
    conn: { phase: 'connected', target: { kind: 'ssh', host: 'box' } },
    client,
    others: [] as { client: typeof client }[],
    requireClient: () => client,
    notice: vi.fn(),
    openUrl: vi.fn(),
    ...over,
  };
  return { app, client, stop, emit: (s: PortsState) => watcher?.(s) };
}

beforeEach(() => env.external.mockClear());
afterEach(() => {
  env.tauri = false;
  vi.unstubAllGlobals();
});

describe('openExternal', () => {
  it('opens a new browser tab without an opener outside the desktop app', async () => {
    const open = vi.spyOn(window, 'open').mockReturnValue(null);
    const { openExternal } = await load();
    await openExternal('http://localhost:3000');
    expect(open).toHaveBeenCalledWith('http://localhost:3000', '_blank', 'noopener');
    expect(env.external).not.toHaveBeenCalled();
  });

  it('hands the url to the native browser in the desktop app', async () => {
    env.tauri = true;
    const { openExternal } = await load();
    await openExternal('http://localhost:3000');
    expect(env.external).toHaveBeenCalledWith('http://localhost:3000');
  });
});

describe('startPorts', () => {
  it('mirrors the watched ports, announces new forwards and flashes the chip', async () => {
    const { startPorts, ports, flushSync } = await load();
    const { app, emit } = fakeApp();
    const stop = startPorts(app as never);
    flushSync();
    emit(state({ added: [fwd(3000)], forwards: [fwd(3000)] }));
    flushSync();
    expect(ports.state.forwards).toHaveLength(1);
    expect(ports.flash).toBe(1);
    expect(app.notice).toHaveBeenCalledWith(expect.objectContaining({ kind: 'portForwarded' }), expect.objectContaining({ run: expect.any(Function) }));
    stop();
  });

  it('announces a forward that closed since the last state', async () => {
    const { startPorts, flushSync } = await load();
    const { app, emit } = fakeApp();
    const stop = startPorts(app as never);
    flushSync();
    emit(state({ forwards: [fwd(3000)] }));
    emit(state({ forwards: [] }));
    expect(app.notice).toHaveBeenCalledWith(expect.objectContaining({ kind: 'portClosed' }));
    stop();
  });

  it('sends the settings to the daemon and to every other host, ignoring their failures', async () => {
    const { startPorts, flushSync } = await load();
    const other = { client: { configurePorts: vi.fn(async () => Promise.reject(new Error('offline'))) } };
    const { app, client } = fakeApp({ others: [] });
    app.others.push(other as never);
    const stop = startPorts(app as never);
    flushSync();
    expect(client.configurePorts).toHaveBeenCalledWith(expect.objectContaining({ autoForward: true }));
    expect(other.client.configurePorts).toHaveBeenCalled();
    stop();
  });

  it('forgets the ports when the app disconnects and stops watching on teardown', async () => {
    const { startPorts, ports, flushSync } = await load();
    const { app, emit, stop: unwatch } = fakeApp({ connected: false });
    ports.state = state({ forwards: [fwd(1)] });
    const stop = startPorts(app as never);
    flushSync();
    expect(ports.state.forwards).toEqual([]);
    expect(unwatch).not.toHaveBeenCalled();
    emit(state({}));
    stop();
  });
});
