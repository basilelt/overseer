import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { MockDaemon } from '../daemon/mock';
import { connectOptions, settings } from '../settings/settings.svelte';
import { app } from '../state.svelte';
import type { HostTarget } from '../types';
import { noteAgentForward, setAgentForward } from './agent-forward';
import { HostLink } from './host-link.svelte';

const prod: HostTarget = { kind: 'ssh', host: 'prod', label: 'prod' };
const conn = app.conn;

beforeEach(() => {
  settings.agentForward = undefined;
  settings.serverBinDir = '';
});

afterEach(() => {
  vi.restoreAllMocks();
  Object.assign(app, { conn, connected: false, others: [] });
  settings.agentForward = undefined;
});

describe('ssh agent forwarding', () => {
  it('is off unless the host was allowed, and never asked for other kinds of hosts', () => {
    expect(connectOptions(prod).forwardAgent).toBe(false);
    settings.agentForward = { prod: true, h1: true };
    expect(connectOptions(prod).forwardAgent).toBe(true);
    expect(connectOptions({ ...prod, host: 'other' }).forwardAgent).toBe(false);
    expect(connectOptions({ kind: 'direct', host: 'h1', label: 'x' }).forwardAgent).toBe(false);
  });

  it('says once per host that the agent was not forwarded, with a way to keep it', () => {
    const notice = vi.spyOn(app, 'notice').mockImplementation(() => {});
    const connect = vi.spyOn(app, 'connect').mockResolvedValue();
    noteAgentForward(app, prod);
    noteAgentForward(app, prod);
    expect(notice).toHaveBeenCalledTimes(1);
    const [entry, action] = notice.mock.calls[0];
    expect(entry.title).toBe('Connected to prod without forwarding your SSH agent');
    expect(entry.body).toContain('Settings > Connection');
    expect(settings.agentForward).toEqual({ prod: false });

    Object.assign(app, { conn: { phase: 'connected', target: prod }, connected: true });
    action!.run();
    expect(settings.agentForward).toEqual({ prod: true });
    expect(connect).toHaveBeenCalledWith(prod);
  });

  it('reconnects an extra host and leaves an unconnected one alone', async () => {
    const remove = vi.spyOn(app, 'removeHost').mockResolvedValue();
    const add = vi.spyOn(app, 'addHost').mockResolvedValue();
    const connect = vi.spyOn(app, 'connect').mockResolvedValue();
    await setAgentForward(app, 'prod', true);
    expect(remove).not.toHaveBeenCalled();
    app.others = [new HostLink(prod, new MockDaemon({ live: false }))];
    await setAgentForward(app, 'prod', false);
    expect(remove).toHaveBeenCalledWith('ssh:prod');
    expect(add).toHaveBeenCalledWith(prod, false);
    expect(connect).not.toHaveBeenCalled();
    expect(settings.agentForward).toEqual({ prod: false });
  });

  it('is reported when the connection says the agent was left out', async () => {
    const notice = vi.spyOn(app, 'notice').mockImplementation(() => {});
    app.onActiveState({ phase: 'connected', target: prod }, app.conn);
    app.onActiveState({ phase: 'connected', target: prod, agentForward: true }, app.conn);
    await new Promise((r) => setTimeout(r));
    expect(notice).not.toHaveBeenCalled();
    app.onActiveState({ phase: 'connected', target: prod, agentForward: false }, app.conn);
    await vi.waitFor(() => expect(notice).toHaveBeenCalledTimes(1));
  });

  it('is reported by an extra host too, until it closes', async () => {
    const link = new HostLink(prod, new MockDaemon({ live: false }));
    const off = vi.fn();
    link.onAgentOff = off;
    link.onState({ phase: 'connected', target: prod, agentForward: false });
    expect(off).toHaveBeenCalledTimes(1);
    await link.close();
    link.onState({ phase: 'connected', target: prod, agentForward: false });
    expect(off).toHaveBeenCalledTimes(1);
  });
});
