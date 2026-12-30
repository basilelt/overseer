import { afterEach, describe, expect, it, vi } from 'vitest';
import { acpKids, KIDS_COOLDOWN_MS, refreshAcpKids, resetAcpKids } from './children.svelte';
import type { AcpSession } from './types';

const s = (id: string, parent?: string | null): AcpSession => ({ id, agent: 'codex', cwd: '/w', state: 'busy', parent });

afterEach(resetAcpKids);

describe('acp children store', () => {
  it('keeps only the sessions a task delegated', async () => {
    await refreshAcpKids(() => ({ acpSessions: async () => [s('a', 'T1'), s('b'), s('c', null)] }));
    expect(acpKids.list.map((x) => x.id)).toEqual(['a']);
  });

  it('does nothing without a client and keeps the list when the daemon fails', async () => {
    await refreshAcpKids(null);
    await refreshAcpKids(() => null);
    expect(acpKids.list).toEqual([]);
    await refreshAcpKids(() => ({ acpSessions: async () => [s('a', 'T1')] }), () => 0);
    await refreshAcpKids(() => ({ acpSessions: () => Promise.reject(new Error('down')) }), () => KIDS_COOLDOWN_MS * 2);
    expect(acpKids.list.map((x) => x.id)).toEqual(['a']);
  });

  it('defers a refresh asked inside the cooldown to its end, once', async () => {
    vi.useFakeTimers();
    try {
      const acpSessions = vi.fn(async () => [s('a', 'T1')]);
      const api = () => ({ acpSessions });
      await refreshAcpKids(api);
      await refreshAcpKids(api);
      await refreshAcpKids(api);
      expect(acpSessions).toHaveBeenCalledTimes(1);
      await vi.advanceTimersByTimeAsync(KIDS_COOLDOWN_MS + 1);
      expect(acpSessions).toHaveBeenCalledTimes(2);
      await vi.advanceTimersByTimeAsync(KIDS_COOLDOWN_MS * 3);
      expect(acpSessions).toHaveBeenCalledTimes(2);
    } finally {
      vi.useRealTimers();
    }
  });

  it('asks the daemon once per cooldown and once at a time', async () => {
    const acpSessions = vi.fn(async () => [s('a', 'T1')]);
    let now = 0;
    const p = refreshAcpKids(() => ({ acpSessions }), () => now);
    await refreshAcpKids(() => ({ acpSessions }), () => now);
    await p;
    now = KIDS_COOLDOWN_MS - 1;
    await refreshAcpKids(() => ({ acpSessions }), () => now);
    expect(acpSessions).toHaveBeenCalledTimes(1);
    now = KIDS_COOLDOWN_MS;
    await refreshAcpKids(() => ({ acpSessions }), () => now);
    expect(acpSessions).toHaveBeenCalledTimes(2);
  });
});
