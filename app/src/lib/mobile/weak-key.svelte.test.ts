import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { SNOOZE_MS, eligible, snoozed, weakKey } from './weak-key.svelte';
import { app } from '../state.svelte';
import { tour } from '../tour/tour.svelte';
import { MockDaemon } from '../daemon/mock';
import { DEMO_KEY } from '../daemon/demo';
import { KEY_WEAK_KEY_SNOOZE } from '../storage';
import type { DaemonClient } from '../daemon/client';

const store = new Map<string, string>();
const gate = { mobile: true, demo: false, tour: false, prompt: false, overlay: false };

beforeEach(() => {
  store.clear();
  vi.stubGlobal('localStorage', {
    getItem: (k: string) => store.get(k) ?? null,
    setItem: (k: string, v: string) => void store.set(k, v),
    removeItem: (k: string) => void store.delete(k),
  });
  weakKey.reset();
  vi.spyOn(tour, 'pending').mockReturnValue(null);
  app.client = new MockDaemon() as unknown as DaemonClient;
  app.mobile = true;
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  tour.phase = null;
  app.mobile = false;
  app.client = null;
  app.conn = { ...app.conn, prompt: undefined };
  app.overlay = null;
  weakKey.reset();
});

describe('eligible', () => {
  it('is true only on the phone app, outside demo, tour, auth prompt and overlays', () => {
    expect(eligible(gate)).toBe(true);
    for (const k of ['demo', 'tour', 'prompt', 'overlay'] as const) expect(eligible({ ...gate, [k]: true }), k).toBe(false);
    expect(eligible({ ...gate, mobile: false })).toBe(false);
  });
});

describe('snoozed', () => {
  it('is false without a stored time, with garbage or a past time', () => {
    expect(snoozed()).toBe(false);
    store.set(KEY_WEAK_KEY_SNOOZE, 'x');
    expect(snoozed()).toBe(false);
    store.set(KEY_WEAK_KEY_SNOOZE, '1000');
    expect(snoozed(2000)).toBe(false);
    expect(snoozed(500)).toBe(true);
  });
});

describe('weak key prompt', () => {
  it('opens for a weak key, naming its type', async () => {
    weakKey.sync();
    await vi.waitFor(() => expect(weakKey.open).toBe(true));
    expect(weakKey.kind).toBe('ed25519');
  });

  it('says at once that the previous key cannot be read, even while snoozed', async () => {
    store.set(KEY_WEAK_KEY_SNOOZE, String(Date.now() + 100_000));
    const m = app.client as unknown as MockDaemon;
    const key = await m.deviceKey();
    m.deviceKey = async () => ({ ...key, previousError: 'not a key' });
    const said = vi.spyOn(app, 'notify').mockImplementation(() => {});
    weakKey.sync();
    await vi.waitFor(() => expect(said).toHaveBeenCalledWith(expect.stringContaining('previous device key cannot be read'), 'error'));
    weakKey.sync();
    expect(said).toHaveBeenCalledTimes(1);
    expect(weakKey.open).toBe(false);
  });

  it('stays closed for a strong key', async () => {
    await (app.client as unknown as MockDaemon).newDeviceKey('mldsa44-ed25519');
    weakKey.sync();
    await vi.waitFor(() => expect(weakKey.checked).toBe(true));
    await Promise.resolve();
    expect(weakKey.open).toBe(false);
  });

  it('stays closed while snoozed, reading the key once per start', async () => {
    store.set(KEY_WEAK_KEY_SNOOZE, String(Date.now() + 1000));
    const spy = vi.spyOn(app.client as MockDaemon, 'deviceKey');
    weakKey.sync();
    weakKey.sync();
    await Promise.resolve();
    await Promise.resolve();
    expect(weakKey.open).toBe(false);
    expect(spy).toHaveBeenCalledTimes(1);
  });

  it('stays closed in the demo, while the tour or an auth prompt is open, and off the phone app', () => {
    const spy = vi.spyOn(app.client as MockDaemon, 'deviceKey');
    store.set(DEMO_KEY, '1');
    weakKey.sync();
    store.delete(DEMO_KEY);
    tour.phase = 'tour';
    weakKey.sync();
    tour.phase = null;
    app.conn = { ...app.conn, prompt: { id: 1 } as never };
    weakKey.sync();
    app.conn = { ...app.conn, prompt: undefined };
    app.mobile = false;
    weakKey.sync();
    expect(spy).not.toHaveBeenCalled();
    expect(weakKey.checked).toBe(false);
  });

  it('waits while a tour is still to be offered, then asks', async () => {
    const pending = vi.spyOn(tour, 'pending').mockReturnValue('whatsNew');
    weakKey.sync();
    expect(weakKey.checked).toBe(false);
    pending.mockReturnValue(null);
    weakKey.sync();
    await vi.waitFor(() => expect(weakKey.open).toBe(true));
  });

  it('asks once per launch, even after Not now is skipped by a reload of the component', async () => {
    const spy = vi.spyOn(app.client as MockDaemon, 'deviceKey');
    weakKey.sync();
    weakKey.sync();
    await vi.waitFor(() => expect(weakKey.open).toBe(true));
    weakKey.dismiss();
    weakKey.sync();
    expect(spy).toHaveBeenCalledTimes(1);
    expect(weakKey.open).toBe(false);
  });

  it('does nothing without a client, and ignores a key that cannot be read', async () => {
    await weakKey.check(null);
    expect(weakKey.checked).toBe(false);
    await weakKey.check({ deviceKey: () => Promise.reject(new Error('locked')) } as never);
    expect(weakKey.open).toBe(false);
  });

  it('Not now closes it and snoozes for 7 days, which a reload keeps', async () => {
    weakKey.sync();
    await vi.waitFor(() => expect(weakKey.open).toBe(true));
    const now = Date.now();
    weakKey.snooze(now);
    expect(weakKey.open).toBe(false);
    expect(store.get(KEY_WEAK_KEY_SNOOZE)).toBe(String(now + SNOOZE_MS));
    weakKey.reset();
    weakKey.sync();
    expect(weakKey.open).toBe(false);
    expect(weakKey.checked).toBe(true);
    expect(snoozed(now + SNOOZE_MS - 1)).toBe(true);
    expect(snoozed(now + SNOOZE_MS + 1)).toBe(false);
  });

  it('Change key closes it and opens the device key screen', () => {
    const open = vi.spyOn(app, 'open').mockImplementation(() => {});
    weakKey.open = true;
    weakKey.change();
    expect(weakKey.open).toBe(false);
    expect(open).toHaveBeenCalledWith('connect', 'devicekey');
  });
});
