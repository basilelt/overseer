import { afterEach, describe, expect, it, vi } from 'vitest';
import { app } from '../state.svelte';
import { COPIED_FLASH_MS } from '../timing';
import { copyFlash } from './copy-flash';

const client = app.client;

function use(copyText: (text: string) => Promise<void>) {
  app.client = { copyText } as unknown as typeof app.client;
}

afterEach(() => {
  app.client = client;
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe('copyFlash', () => {
  it('copies, then flashes for a moment', async () => {
    vi.useFakeTimers();
    const copyText = vi.fn(async () => {});
    use(copyText);
    const states: boolean[] = [];
    await copyFlash('code', (c) => states.push(c));
    expect(copyText).toHaveBeenCalledWith('code');
    expect(states).toEqual([true]);
    vi.advanceTimersByTime(COPIED_FLASH_MS);
    expect(states).toEqual([true, false]);
  });

  it('reports a failed copy without flashing', async () => {
    use(() => Promise.reject(new Error('denied')));
    const notify = vi.spyOn(app, 'notify').mockImplementation(() => {});
    const flash = vi.fn();
    await copyFlash('code', flash);
    expect(flash).not.toHaveBeenCalled();
    expect(notify).toHaveBeenCalledWith('denied', 'error');
  });
});
