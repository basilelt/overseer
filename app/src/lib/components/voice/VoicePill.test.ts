import { afterEach, beforeAll, describe, expect, it, vi } from 'vitest';
import source from './VoicePill.svelte?raw';
import { declOf } from '../../../test/css';

beforeAll(async () => {
  await import('./VoicePill.svelte');
}, 60_000);

async function render(state: Partial<{ phase: string; muted: boolean; suspended: boolean; error: string | null; micWait: boolean; kept: number; ignored: string }>) {
  const { vstate } = await import('../../voice/voice-state.svelte');
  Object.assign(vstate, { phase: 'listening', muted: false, suspended: false, error: null, micWait: false, kept: 0, ignored: '' }, state);
  const { render } = await import('svelte/server');
  const { default: Pill } = await import('./VoicePill.svelte');
  let html = render(Pill, { props: {} }).body;
  for (let prev = ''; prev !== html; ) {
    prev = html;
    html = html.replace(/<!--[\s\S]*?--!?>/g, '');
  }
  return html;
}

afterEach(() => {
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
});

describe('VoicePill', () => {
  it('states that it is listening and offers mute and stop', async () => {
    const html = await render({});
    expect(html).toContain('Listening');
    expect(html).toContain('aria-label="Mute"');
    expect(html).toContain('aria-label="Stop voice"');
    expect(html).toContain('role="status"');
  });

  it('shows hearing, speaking and waiting states', async () => {
    expect(await render({ phase: 'hearing' })).toContain('Hearing you');
    expect(await render({ phase: 'speaking' })).toContain('talk to interrupt');
    expect(await render({ phase: 'waiting' })).toContain('Agent is working');
    expect(await render({ phase: 'transcribing' })).toContain('Transcribing');
  });

  it('says it waits for microphone permission instead of listening while the prompt is open', async () => {
    const html = await render({ micWait: true });
    expect(html).toContain('Waiting for microphone permission');
    expect(html).not.toContain('>Listening<');
  });

  it('shows muted with an unmute control', async () => {
    const html = await render({ muted: true });
    expect(html).toContain('Muted');
    expect(html).toContain('aria-label="Unmute"');
    expect(html).toContain('aria-pressed="true"');
  });

  it('says why it is paused while the app is hidden', async () => {
    expect(await render({ suspended: true })).toContain('Paused while the app is hidden');
  });

  it('shows the error with a dismiss button and no mute when voice is off', async () => {
    const html = await render({ phase: 'off', error: 'mic-denied' });
    expect(html).toContain('Microphone access was denied');
    expect(html).toContain('aria-label="Dismiss"');
    expect(html).not.toContain('aria-label="Mute"');
  });

  it('keeps the controls next to a transient error while running', async () => {
    const html = await render({ error: 'stt-offline' });
    expect(html).toContain('did not answer');
    expect(html).toContain('aria-label="Mute"');
    expect(html).toContain('aria-label="Dismiss"');
  });

  it('offers to retry or discard the words it keeps, voice on or off', async () => {
    for (const phase of ['listening', 'off']) {
      const html = await render({ phase, error: 'stt-offline', kept: 1 });
      expect(html).toContain('What you said is kept');
      expect(html).toContain('>Retry<');
      expect(html).toContain('aria-label="Discard the unsent words"');
    }
    expect(await render({ phase: 'off', kept: 1 })).toContain('Transcribing');
  });

  it('shows what it took for the reply with a way to send it', async () => {
    const html = await render({ ignored: 'Postgres' });
    expect(html).toContain('Not sent, it sounded like the reply: Postgres');
    expect(html).toContain('>Send<');
    expect(html).toContain('aria-label="Dismiss"');
  });

  it('does not send users of the web version to a server setting that is not there', async () => {
    vi.stubEnv('VITE_WEB', '1');
    const html = await render({ phase: 'off', error: 'stt-unsupported' });
    expect(html).toContain('This browser has no speech recognition');
    expect(html).not.toContain('Settings');
  });

  it('floats centered above the composer on desktop so it never covers it', () => {
    expect(declOf(source, '.pill', 'left')).toBe('50%');
    expect(declOf(source, '.pill', 'bottom')).toBe('calc(96px + var(--safe-bottom, env(safe-area-inset-bottom, 0px)))');
    expect(declOf(source, '.pill.phone', 'bottom')).toBe('auto');
  });
});
