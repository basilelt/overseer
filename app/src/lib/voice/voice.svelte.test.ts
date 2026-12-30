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
    mic: { startCapture: vi.fn(), stopCapture: vi.fn(), discardCapture: vi.fn(), close: vi.fn() },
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
  hoisted.visible.value = true;
  vi.clearAllMocks();
});

afterEach(() => {
  voice.stop();
});

const tick = () => new Promise((r) => setTimeout(r, 0));

describe('voice controller', () => {
  it('starts listening, shows the state, and stops', async () => {
    voice.start();
    await tick();
    expect(vstate).toMatchObject({ phase: 'listening', muted: false, error: null });
    expect(hoisted.handlers).not.toBeNull();
    voice.toggle();
    expect(vstate.phase).toBe('off');
    expect(hoisted.mic.close).toHaveBeenCalled();
  });

  it('toggles on, mutes and unmutes', async () => {
    voice.toggle();
    await tick();
    voice.toggleMute();
    expect(vstate.muted).toBe(true);
    voice.toggleMute();
    expect(vstate.muted).toBe(false);
    expect(voice.on).toBe(true);
  });

  it('pauses while the app is hidden and resumes when it is shown again', async () => {
    voice.start();
    await tick();
    hoisted.visible.value = false;
    hoisted.pres.forEach((f) => f());
    expect(vstate.suspended).toBe(true);
    hoisted.visible.value = true;
    hoisted.pres.forEach((f) => f());
    expect(vstate.suspended).toBe(false);
  });

  it('keeps listening while hidden when background listening is allowed', async () => {
    settings.voiceBackground = true;
    hoisted.visible.value = false;
    voice.start();
    await tick();
    expect(vstate.suspended).toBe(false);
    settings.voiceBackground = false;
    hoisted.pres.forEach((f) => f());
    expect(vstate.suspended).toBe(true);
  });

  it('unbinds the presence listener when the microphone fails', async () => {
    const { openMic } = await import('./mic');
    (openMic as ReturnType<typeof vi.fn>).mockRejectedValueOnce(Object.assign(new Error('no'), { code: 'mic-denied' }));
    voice.start();
    await tick();
    expect(vstate.phase).toBe('off');
    expect(hoisted.pres.size).toBe(0);
    voice.start();
    await tick();
    expect(hoisted.pres.size).toBe(1);
  });

  it('unbinds the presence listener when the microphone is lost', async () => {
    voice.start();
    await tick();
    hoisted.handlers?.onLost();
    expect(vstate.phase).toBe('off');
    expect(hoisted.pres.size).toBe(0);
  });

  it('starts paused when the app is already hidden', async () => {
    hoisted.visible.value = false;
    voice.start();
    expect(vstate.suspended).toBe(true);
  });

  it('keeps the denied error after stopping until it is dismissed', async () => {
    const { openMic } = await import('./mic');
    (openMic as ReturnType<typeof vi.fn>).mockRejectedValueOnce(Object.assign(new Error('no'), { code: 'mic-denied' }));
    voice.start();
    await tick();
    expect(vstate).toMatchObject({ phase: 'off', error: 'mic-denied' });
    voice.dismissError();
    expect(vstate.error).toBeNull();
  });

  it('publishes the permission wait to the pill and clears it once the microphone opens', async () => {
    vi.useFakeTimers();
    try {
      const { openMic } = await import('./mic');
      let grant!: (m: unknown) => void;
      (openMic as ReturnType<typeof vi.fn>).mockImplementationOnce(() => new Promise((r) => (grant = r)));
      voice.start();
      expect(vstate.micWait).toBe(false);
      await vi.advanceTimersByTimeAsync(500);
      expect(vstate.micWait).toBe(true);
      grant(hoisted.mic);
      await vi.advanceTimersByTimeAsync(0);
      expect(vstate.micWait).toBe(false);
    } finally {
      vi.useRealTimers();
    }
  });

  it('reads the selected session through the agent port', () => {
    expect(port.selectedLine()).toBe('l1');
    expect(port.state('l1')).toEqual({ busy: false, needsInput: false });
    expect(port.state('x')).toBeNull();
    hoisted.app.data.lines[0].local = { busy: true, needsInput: true };
    expect(port.state('l1')).toEqual({ busy: true, needsInput: true });
    hoisted.app.selected = null;
    expect(port.selectedLine()).toBeNull();
    hoisted.app.selected = { lineId: 'l1' };
  });

  it('forwards activity from both event sources and stops listening', async () => {
    const fn = vi.fn();
    const off = port.onActivity(fn);
    expect(hoisted.ch.size).toBe(2);
    hoisted.ch.forEach((f) => f());
    expect(fn).toHaveBeenCalledTimes(2);
    off();
    expect(hoisted.ch.size).toBe(0);
    await port.broadcast({ text: 'x' });
    await port.chat('l1', {});
    expect(hoisted.app.api.broadcast).toHaveBeenCalled();
  });
});
