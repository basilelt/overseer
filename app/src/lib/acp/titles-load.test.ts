import { afterEach, describe, expect, it, vi } from 'vitest';

const sessions = vi.hoisted(() => vi.fn(async () => [{ id: 's1', agent: 'goose', cwd: '/w', state: 'ready', title: ' Fix it ' }]));
vi.mock('./api', () => ({ acpApi: () => ({ acpSessions: sessions }) }));

afterEach(async () => {
  const m = await import('./titles-load');
  m.resetTitlesLoader();
  m.resetAcpTitles();
  sessions.mockClear();
});

describe('ACP titles loader', () => {
  it('loads the titles of every session through the shared api', async () => {
    const m = await import('./titles-load');
    const { acpTitles } = await import('./titles.svelte');
    m.loadAcpTitles();
    await vi.waitFor(() => expect(acpTitles.get('s1')).toBe('Fix it'));
    expect(sessions).toHaveBeenCalledTimes(1);
  });
});
