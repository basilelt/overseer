// @vitest-environment happy-dom
import { flushSync } from 'svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { MicHandlers } from './mic';

const hoisted = vi.hoisted(() => {
  const ch = new Set<() => void>();
  const pres = new Set<() => void>();
  return {
    ch,
    pres,
    app: {
      selected: { lineId: 'l1' } as { lineId: string } | null,
      data: { lines: [{ line: { id: 'l1' }, local: { busy: false } }] as { line: { id: string }; local?: { busy?: boolean; needsInput?: boolean } }[] },
      api: { broadcast: vi.fn(async () => ({ id: 'b', results: [{ target: 'l1', result: 'sent' }] })), chat: vi.fn(async () => ({ cursor: 3, entries: [] })) },
      onChange: (fn: () => void) => (ch.add(fn), () => ch.delete(fn)),
      onChat: (fn: () => void) => (ch.add(fn), () => ch.delete(fn)),
    },
    visible: { value: true },
    handlers: null as MicHandlers | null,
    mic: { startCapture: vi.fn(), stopCapture: vi.fn(), close: vi.fn() },
  };
});

vi.mock('../state.svelte', () => ({ app: hoisted.app }));
vi.mock('../presence', () => ({ presence: () => ({ visible: hoisted.visible.value, focused: true }), onPresence: (fn: () => void) => (hoisted.pres.add(fn), () => hoisted.pres.delete(fn)) }));
vi.mock('./mic', () => ({
  openMic: vi.fn(async (h: MicHandlers) => {
    hoisted.handlers = h;
    return hoisted.mic;
  }),
}));

const { voice, port } = await import('./voice.svelte');
const { vstate } = await import('./voice-state.svelte');
const { settings } = await import('../settings/settings.svelte');

beforeEach(() => {
  vi.stubGlobal('webkitSpeechRecognition', class {});
  hoisted.visible.value = true;
  vi.clearAllMocks();
});

afterEach(() => {
  voice.stop();
});

const tick = () => new Promise((r) => setTimeout(r, 0));

describe('voice settings reactivity', () => {
  it('applies the background toggle at once while hidden, without a presence event', async () => {
    settings.voiceBackground = true;
    hoisted.visible.value = false;
    voice.start();
    await tick();
    expect(vstate.suspended).toBe(false);
    settings.voiceBackground = false;
    flushSync();
    expect(vstate.suspended).toBe(true);
    settings.voiceBackground = true;
    flushSync();
    expect(vstate.suspended).toBe(false);
    settings.voiceBackground = false;
  });

  it('stops watching settings once voice stops', async () => {
    settings.voiceBackground = false;
    hoisted.visible.value = false;
    voice.start();
    expect(vstate.suspended).toBe(true);
    voice.stop();
    settings.voiceBackground = true;
    flushSync();
    expect(vstate.suspended).toBe(true);
    settings.voiceBackground = false;
  });
});
