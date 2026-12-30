import { afterEach, describe, expect, it, vi } from 'vitest';
import { api } from '../../daemon/api';
import { MockDaemon } from '../../daemon/mock';

async function rendered(stored: Record<string, unknown> | null) {
  vi.resetModules();
  vi.stubGlobal('localStorage', { getItem: () => (stored ? JSON.stringify(stored) : null), setItem: () => {} });
  const { render } = await import('svelte/server');
  const { app } = await import('../../state.svelte');
  app.overlayArg = 'skills';
  const { default: Dialog } = await import('./SettingsDialog.svelte');
  return render(Dialog, { props: { onclose: () => {} } }).body;
}

const input = (html: string) => html.match(/<input[^>]*data-tour="proof-images"[^>]*>/)?.[0];

afterEach(() => vi.unstubAllGlobals());

describe('settings proof images switch', () => {
  it('is off by default and says who can see the images', async () => {
    const html = await rendered(null);
    expect(html).toContain('Show visual proof images in pull requests');
    expect(html).toContain('on a public repository that is everyone');
    expect(input(html)).toContain('type="checkbox"');
    expect(input(html)).not.toMatch(/checked/);
  });

  it('shows the switch on once the user chose it', async () => {
    expect(input(await rendered({ proofImagesInPr: true }))).toMatch(/checked/);
  });

  it('reads and writes the daemon setting', async () => {
    const a = api(new MockDaemon({ live: false, delayMs: 0 }));
    expect(await a.proofImagesInPr()).toEqual({ value: false });
    expect(await a.setProofImagesInPr(true)).toEqual({ value: true });
    expect(await a.proofImagesInPr()).toEqual({ value: true });
  });
});
