import { afterEach, beforeAll, describe, expect, it, vi } from 'vitest';

async function rendered() {
  vi.resetModules();
  vi.stubGlobal('localStorage', { getItem: () => null, setItem: () => {} });
  const { render } = await import('svelte/server');
  const { app } = await import('../../state.svelte');
  app.connected = true;
  app.overlayArg = 'skills';
  const { default: Dialog } = await import('./SettingsDialog.svelte');
  return render(Dialog, { props: { onclose: () => {} } }).body;
}

beforeAll(async () => {
  await Promise.all([import('svelte/server'), import('./SettingsDialog.svelte')]);
}, 60_000);

afterEach(() => vi.unstubAllGlobals());

describe('settings voice section', () => {
  it('lists the voice controls under Agents with off-by-default switches', async () => {
    const html = await rendered();
    expect(html).toContain('>Voice<');
    expect(html).toContain('Start voice when Overseer opens');
    expect(html).toContain('Keep listening while the app is hidden');
    expect(html).toContain('Speak the replies');
    expect(html).toContain('Pause that ends your turn');
    expect(html).toContain('Transcription server URL');
    expect(html).toContain('OpenAI-compatible');
    expect(html).toContain('Look for a local whisper.cpp');
    expect(html).toMatch(/<input[^>]*type="password"[^>]*autocomplete="off"/);
  });

  it('offers the three recognition modes', async () => {
    const html = await rendered();
    for (const o of ['Automatic', 'This device', 'Transcription server']) expect(html).toContain(`>${o}<`);
  });

  it('explains in the web version why there is no transcription server, instead of offering one', async () => {
    vi.stubEnv('VITE_WEB', '1');
    const html = await rendered();
    vi.unstubAllEnvs();
    expect(html).toContain('A transcription server cannot be used here');
    for (const gone of ['Transcription server URL', 'Look for a local whisper.cpp', 'Transcription API key']) expect(html).not.toContain(gone);
    expect(html).toContain('Speak the replies');
  });
});
