import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { MicHandlers } from './mic';
import { keptStore } from './kept-store';
import { mockIdb } from './mock-idb';

const hoisted = vi.hoisted(() => {
  const ch = new Set<() => void>();
  const pres = new Set<() => void>();
  return {
    ch,
    pres,
    app: {
      conn: { target: { kind: 'local' } },
      selected: { lineId: 'l1' } as { lineId: string } | null,
      data: { lines: [{ line: { id: 'l1', agent: 'claude' }, local: { busy: false } }] as { line: { id: string; agent?: string; state?: string }; local?: { busy?: boolean; needsInput?: boolean } }[] },
      api: { broadcast: vi.fn(async () => ({ id: 'b', results: [{ target: 'l1', result: 'sent' }] })), chat: vi.fn(async () => ({ cursor: 3, entries: [] })) },
      notify: vi.fn(),
      onChange: (fn: () => void) => (ch.add(fn), () => ch.delete(fn)),
      onChat: (fn: () => void) => (ch.add(fn), () => ch.delete(fn)),
    },
    visible: { value: true },
    handlers: null as MicHandlers | null,
    mic: { startCapture: vi.fn(), stopCapture: vi.fn(async () => ({ pcm: new Float32Array(16000), rate: 16000 })), close: vi.fn() },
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
const { chatDrafts } = await import('../chat/chat-drafts');
const { vstate } = await import('./voice-state.svelte');
const { settings } = await import('../settings/settings.svelte');

beforeEach(() => {
  vi.stubGlobal('webkitSpeechRecognition', class {});
  hoisted.visible.value = true;
  vi.clearAllMocks();
});

afterEach(() => {
  voice.stop();
  vi.unstubAllGlobals();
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

  describe('with a transcription server', () => {
    const SPEECH = 0.12;
    const QUIET = 0.003;
    const say = async (heard: () => Response | Promise<Response>) => {
      vi.stubGlobal('fetch', vi.fn(async () => heard()));
      hoisted.handlers!.onFrames(Array(30).fill(QUIET));
      hoisted.handlers!.onFrames(Array(30).fill(SPEECH));
      hoisted.handlers!.onFrames(Array(60).fill(QUIET));
      for (let i = 0; i < 5; i++) await tick();
    };
    const text = (s: string) => () => new Response(JSON.stringify({ text: s }));

    beforeEach(async () => {
      settings.voiceSttUrl = 'http://127.0.0.1:1/v1/audio/transcriptions';
      hoisted.app.data.lines[0].local = { busy: false };
      voice.start();
      await tick();
    });

    afterEach(() => {
      voice.stop();
      voice.dismissError();
      settings.voiceSttUrl = '';
      chatDrafts.delete('l1');
      vi.unstubAllGlobals();
    });

    it('puts a message the agent refused in the message box of the session', async () => {
      hoisted.app.api.broadcast.mockResolvedValueOnce({ id: 'b', results: [{ target: 'l1', result: 'refused' }] });
      await say(text('run the tests'));
      expect(chatDrafts.get('l1')).toBe('run the tests');
      expect(vstate.error).toBe('send-failed');
      expect(hoisted.app.notify).not.toHaveBeenCalled();
    });

    it('keeps the words for Retry when the session has no chat to put them in', async () => {
      hoisted.app.data.lines[0].line.agent = 'opencode';
      hoisted.app.api.broadcast.mockResolvedValueOnce({ id: 'b', results: [{ target: 'l1', result: 'refused' }] });
      await say(text('run the tests'));
      expect(chatDrafts.get('l1')).toBeUndefined();
      expect(vstate).toMatchObject({ error: 'not-sent', kept: 1 });
      voice.retry();
      for (let i = 0; i < 5; i++) await tick();
      expect(hoisted.app.api.broadcast).toHaveBeenCalledTimes(2);
      expect(vstate).toMatchObject({ error: null, kept: 0 });
      hoisted.app.data.lines[0].line.agent = 'claude';
    });

    it.each(['held', 'hung-up'])('sends the kept words to the open session on Retry when theirs is %s', async (state) => {
      const { line } = hoisted.app.data.lines[0];
      Object.assign(line, { agent: 'opencode', state });
      hoisted.app.data.lines.push({ line: { id: 'l2' }, local: { busy: false } });
      hoisted.app.api.broadcast.mockResolvedValueOnce({ id: 'b', results: [{ target: 'l1', result: 'refused' }] });
      await say(text('run the tests'));
      expect(vstate).toMatchObject({ error: 'not-sent', kept: 1 });
      const { selected } = hoisted.app;
      hoisted.app.selected = { ...selected, lineId: 'l2' } as typeof selected;
      voice.retry();
      for (let i = 0; i < 5; i++) await tick();
      expect(hoisted.app.api.broadcast).toHaveBeenLastCalledWith(expect.objectContaining({ lineIds: ['l2'] }));
      hoisted.app.selected = selected;
      hoisted.app.data.lines.pop();
      Object.assign(line, { agent: 'claude', state: undefined });
    });

    it('keeps the audio when the server is down, even once voice is stopped, and sends it on Retry', async () => {
      await say(() => Promise.reject(new Error('down')));
      expect(vstate).toMatchObject({ error: 'stt-offline', kept: 1 });
      voice.stop();
      expect(vstate).toMatchObject({ phase: 'off', error: 'stt-offline', kept: 1 });
      voice.start();
      await tick();
      expect(vstate.kept).toBe(1);
      vi.stubGlobal('fetch', vi.fn(async () => text('saved words')()));
      voice.retry();
      for (let i = 0; i < 5; i++) await tick();
      expect(hoisted.app.api.broadcast).toHaveBeenCalledWith(expect.objectContaining({ text: 'saved words', lineIds: ['l1'] }));
      expect(vstate).toMatchObject({ error: null, kept: 0 });
    });

    it('says where the half sentence went when voice is stopped while talking', async () => {
      vi.stubGlobal('fetch', vi.fn(async () => text('fix the')()));
      hoisted.handlers!.onFrames(Array(30).fill(QUIET));
      hoisted.handlers!.onFrames(Array(30).fill(SPEECH));
      expect(vstate.phase).toBe('hearing');
      voice.stop();
      for (let i = 0; i < 5; i++) await tick();
      expect(chatDrafts.get('l1')).toBe('fix the');
      expect(hoisted.app.notify).toHaveBeenCalledTimes(1);
    });
  });

  it('never uses a transcription server in the web version', async () => {
    vi.stubEnv('VITE_WEB', '1');
    settings.voiceSttUrl = 'http://127.0.0.1:1/v1/audio/transcriptions';
    settings.voiceStt = 'endpoint';
    vi.stubGlobal('webkitSpeechRecognition', undefined);
    voice.start();
    await tick();
    expect(vstate).toMatchObject({ phase: 'off', error: 'stt-unsupported' });
    vi.stubGlobal('webkitSpeechRecognition', class {});
    voice.start();
    await tick();
    expect(vstate).toMatchObject({ phase: 'listening', error: null });
    settings.voiceSttUrl = '';
    settings.voiceStt = 'auto';
    vi.unstubAllEnvs();
  });

  it('starts on the first click when the browser wants one, but not on a click on its own controls', async () => {
    const win = new EventTarget();
    vi.stubGlobal('window', win);
    class El extends EventTarget {
      constructor(private pill: boolean) {
        super();
      }
      closest = () => (this.pill ? this : null);
    }
    vi.stubGlobal('Element', El);
    const click = (pill: boolean) => {
      const e = new Event('pointerup');
      Object.defineProperty(e, 'target', { value: new El(pill) });
      win.dispatchEvent(e);
    };
    const { openMic } = await import('./mic');
    const opened = openMic as ReturnType<typeof vi.fn>;
    opened.mockRejectedValueOnce(Object.assign(new Error('no'), { code: 'mic-blocked' }));
    voice.start();
    await tick();
    expect(vstate).toMatchObject({ phase: 'off', error: 'mic-blocked' });
    click(true);
    expect(opened).toHaveBeenCalledTimes(1);
    click(false);
    await tick();
    expect(opened).toHaveBeenCalledTimes(2);
    expect(vstate).toMatchObject({ phase: 'listening', error: null });
    click(false);
    await tick();
    expect(opened).toHaveBeenCalledTimes(2);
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

  it('shows what was kept before a reload with Retry, without listening', async () => {
    const m = mockIdb();
    vi.stubGlobal('indexedDB', m.idb);
    vi.stubGlobal('navigator', { locks: m.locks });
    keptStore().save({ to: null, text: 'fix it' });
    vi.resetModules();
    const { voice: again } = await import('./voice.svelte');
    const { vstate: shown } = await import('./voice-state.svelte');
    await again.restoreKept();
    expect(shown).toMatchObject({ phase: 'off', kept: 1, error: 'no-session' });
    again.retry();
    await vi.waitFor(() => expect(shown).toMatchObject({ kept: 0, error: null }));
    expect(hoisted.app.api.broadcast).toHaveBeenCalledTimes(1);
    expect(m.data.size).toBe(0);
  });
});
