import { afterEach, describe, expect, it, vi } from 'vitest';
import { connNow, serverBanner } from './server';
import type { ConnState } from '../types';

const target = { kind: 'ssh' as const, host: 'workstation', label: 'workstation' };
const conn = (s: Partial<ConnState>): ConnState => ({ phase: 'connected', target, version: '0.7.0', ...s });
const update = (terms: number) => ({ running: '0.7.0', installed: '0.8.0', terms, reason: 'hot upgrade: not found' });

describe('server update banner', () => {
  it('stays hidden without a pending update or while not connected', () => {
    expect(serverBanner(conn({}))).toBeNull();
    expect(serverBanner(conn({ phase: 'reconnecting', server: update(2) }))).toBeNull();
    expect(serverBanner(conn({ phase: 'error', server: update(2) }))).toBeNull();
  });

  it('counts the terminals that a restart closes', () => {
    expect(serverBanner(conn({ server: update(3) }))).toEqual({
      text: 'Server 0.8.0 installed — restart the server to use it (3 terminals will close)',
      id: 'ssh:workstation:0.7.0:0.8.0',
      version: '0.8.0',
      running: '0.7.0',
      restart: true,
      reason: 'hot upgrade: not found',
    });
    expect(serverBanner(conn({ server: update(1) }))?.text).toContain('(1 terminal will close)');
    expect(serverBanner(conn({ server: update(0) }))?.text).toBe('Server 0.8.0 installed — restart the server to use it');
  });

  it('says how many running agents a restart interrupts', () => {
    expect(serverBanner(conn({ server: { ...update(0), turns: 1 } }))).toMatchObject({ restart: true, text: 'Server 0.8.0 installed — restart the server to use it · 1 running agent will be interrupted' });
    expect(serverBanner(conn({ server: { ...update(2), turns: 3 } }))?.text).toContain('(2 terminals will close) · 3 running agents will be interrupted');
  });

  it('says that an update waits for the running agents', () => {
    const waiting = (turns: number) => serverBanner(conn({ server: { ...update(0), turns, waiting: true } }));
    expect(waiting(1)?.text).toBe('Server 0.8.0 waits for 1 running agent');
    expect(waiting(2)?.text).toBe('Server 0.8.0 waits for 2 running agents');
    expect(waiting(2)?.restart).toBe(false);
  });

  it('stays dismissed for the same host and versions only', () => {
    expect(serverBanner(conn({ server: update(2) }), 'ssh:workstation:0.7.0:0.8.0')).toBeNull();
    expect(serverBanner(conn({ server: { ...update(2), installed: '0.8.1' } }), 'ssh:workstation:0.7.0:0.8.0')?.version).toBe('0.8.1');
    expect(serverBanner(conn({ target: { kind: 'local', label: 'Local' }, server: update(2) }), 'ssh:workstation:0.7.0:0.8.0')?.id).toBe('local::0.7.0:0.8.0');
  });
});

describe('an update that waited for agents', () => {
  const waiting = conn({ server: { ...update(0), turns: 1, waiting: true } });
  const now = (c: ConnState, v: object | Error) => connNow(c, async () => (v instanceof Error ? Promise.reject(v) : (v as never)), []);

  it('is asked about only while it waits', async () => {
    const plain = conn({ server: update(1) });
    expect(await connNow(plain, () => Promise.reject(new Error('asked')), [])).toBe(plain);
  });

  afterEach(() => void vi.useRealTimers());

  it('keeps the banner while the server still waits or does not say', async () => {
    for (const v of [{ version: '0.7.0', upgrading: true }, { version: '0.7.0' }]) expect(await now(waiting, v)).toBe(waiting);
  });

  it('asks a server that does not answer a few times, then keeps the banner', async () => {
    vi.useFakeTimers();
    const version = vi.fn().mockRejectedValue(new Error('down'));
    const p = connNow(waiting, version, []);
    await vi.runAllTimersAsync();
    expect(await p).toBe(waiting);
    expect(version).toHaveBeenCalledTimes(3);
    version.mockRejectedValueOnce(new Error('down')).mockResolvedValue({ version: '0.8.0', upgrading: false });
    const q = connNow(waiting, version, []);
    await vi.runAllTimersAsync();
    expect((await q).server).toBeUndefined();
  });

  it('drops the banner once the new server answers and offers a restart when the update was given up', async () => {
    expect(await now(waiting, { version: '0.8.0', upgrading: false })).toMatchObject({ version: '0.8.0', server: undefined });
    expect((await now(waiting, { version: '0.7.0', upgrading: false })).server).toMatchObject({ waiting: false, turns: 0 });
  });
});
