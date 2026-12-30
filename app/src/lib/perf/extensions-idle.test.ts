import { afterEach, describe, expect, it, vi } from 'vitest';
import { reloadExtensions, extensions } from '../extensions/extensions.svelte';
import { app } from '../state.svelte';
import type { DaemonClient } from '../daemon/client';
import type { DaemonEvent } from '../types';

const at = '2026-10-29T10:00:00Z';
const events = (type: string, n: number): DaemonEvent[] => Array.from({ length: n }, (_, i) => ({ id: String(i), type, at, data: { extension: 'x', line: { id: `l${i}` } } }) as DaemonEvent);

const client = (list: unknown[] = []) => {
  const request = vi.fn(async () => list);
  return { request, c: { request } as unknown as DaemonClient };
};

afterEach(() => {
  extensions.list = [];
  app.client = null;
});

describe('extensions cost nothing until used', () => {
  it('asks nothing of the daemon for a burst of ordinary events', () => {
    const { request, c } = client();
    app.client = c;
    app.onEvents(events('line.updated', 500));
    expect(request).not.toHaveBeenCalled();
  });

  it('reloads once for a burst of change events, not once per event', async () => {
    const { request, c } = client();
    app.client = c;
    app.onEvents(events('extensions.changed', 50));
    await vi.waitFor(() => expect(request).toHaveBeenCalled());
    await new Promise((r) => setTimeout(r, 0));
    expect(request.mock.calls.length).toBeLessThanOrEqual(2);
  });

  it('does the same work for 1 and for 10 reload requests made while one is running', async () => {
    const one = client();
    await reloadExtensions(one.c);
    const many = client();
    await Promise.all(Array.from({ length: 10 }, () => reloadExtensions(many.c)));
    expect(one.request.mock.calls.length).toBe(1);
    expect(many.request.mock.calls.length).toBeLessThanOrEqual(2);
  });

  it('keeps the derived list of enabled extensions empty when none exists', async () => {
    await reloadExtensions(client().c);
    expect(extensions.list).toEqual([]);
    expect(extensions.active).toEqual([]);
  });
});
