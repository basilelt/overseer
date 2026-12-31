import { afterEach, describe, expect, it, vi } from 'vitest';
import { LAST_WORDS_MS, STOP_MS, MicError, micFailure, openMic, RESUME_MS } from './mic';

const echoFree = vi.hoisted(() => ({ echoFreeMic: vi.fn(async (): Promise<unknown> => null), stopEchoFree: vi.fn() }));
vi.mock('./echo-free', () => echoFree);

const handlers = { onFrames: vi.fn(), onLost: vi.fn() };

afterEach(() => vi.unstubAllGlobals());

describe('micFailure', () => {
  it('maps permission errors to denied and the rest to unavailable', () => {
    for (const name of ['NotAllowedError', 'SecurityError', 'PermissionDeniedError']) expect(micFailure({ name })).toBe('mic-denied');
    for (const name of ['NotFoundError', 'OverconstrainedError', 'NotReadableError']) expect(micFailure({ name })).toBe('mic-unavailable');
    expect(micFailure(null)).toBe('mic-unavailable');
  });
});

describe('openMic', () => {
  it('fails as unavailable without media devices or AudioWorklet', async () => {
    vi.stubGlobal('navigator', {});
    await expect(openMic(handlers)).rejects.toMatchObject({ code: 'mic-unavailable' });
    vi.stubGlobal('navigator', { mediaDevices: { getUserMedia: vi.fn() } });
    vi.stubGlobal('AudioWorkletNode', undefined);
    await expect(openMic(handlers)).rejects.toBeInstanceOf(MicError);
  });

  it('fails as denied when the user refuses the microphone', async () => {
    vi.stubGlobal('AudioWorkletNode', class {});
    vi.stubGlobal('navigator', { mediaDevices: { getUserMedia: vi.fn().mockRejectedValue(Object.assign(new Error('no'), { name: 'NotAllowedError' })) } });
    await expect(openMic(handlers)).rejects.toMatchObject({ code: 'mic-denied' });
  });

  it('asks for echo cancellation and releases the stream when audio cannot start', async () => {
    const stop = vi.fn();
    const getUserMedia = vi.fn().mockResolvedValue({ getTracks: () => [{ stop }] });
    const addModule = vi.fn(() => Promise.reject(new Error('no worklet')));
    vi.stubGlobal('AudioWorkletNode', class {});
    vi.stubGlobal('navigator', { mediaDevices: { getUserMedia } });
    vi.stubGlobal(
      'AudioContext',
      class {
        audioWorklet = { addModule: addModule };
        close = () => Promise.resolve();
      },
    );
    await expect(openMic(handlers)).rejects.toMatchObject({ code: 'mic-unavailable' });
    expect(getUserMedia.mock.calls[0][0].audio).toMatchObject({ echoCancellation: true, noiseSuppression: true, autoGainControl: true });
    expect(stop).toHaveBeenCalled();
    expect((addModule.mock.calls as unknown as string[][])[0][0]).toMatch(/^https?:\/\/.*voice-worklet\.js$/);
  });

  function device(ctx: object, port: { onmessage: ((e: { data: unknown }) => void) | null; postMessage: (m: unknown) => void } = { onmessage: null, postMessage: () => {} }) {
    const rates: (number | undefined)[] = [];
    const stop = vi.fn();
    vi.stubGlobal(
      'AudioWorkletNode',
      class {
        port = port;
        disconnect = vi.fn();
      },
    );
    vi.stubGlobal('navigator', { mediaDevices: { getUserMedia: vi.fn().mockResolvedValue({ getTracks: () => [{ stop }], getAudioTracks: () => [] }) } });
    vi.stubGlobal(
      'AudioContext',
      class {
        state = 'running';
        sampleRate: number;
        audioWorklet = { addModule: () => Promise.resolve() };
        resume = () => Promise.resolve();
        createMediaStreamSource = () => ({ connect: vi.fn() });
        close = () => Promise.resolve();
        constructor(o?: { sampleRate?: number }) {
          rates.push(o?.sampleRate);
          this.sampleRate = o?.sampleRate ?? 48000;
          Object.assign(this, ctx);
        }
      },
    );
    return { rates, stop, port };
  }

  it('reports audio that waits for a click instead of hanging on it', async () => {
    vi.useFakeTimers();
    try {
      const { stop } = device({ state: 'suspended', resume: () => new Promise(() => {}) });
      const opened = expect(openMic(handlers)).rejects.toMatchObject({ code: 'mic-blocked' });
      await vi.advanceTimersByTimeAsync(RESUME_MS);
      await opened;
      expect(stop).toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });

  it('listens to the microphone without the echo where the app sets one up, and gives it back when it stops', async () => {
    const { stop } = device({});
    const clean = { getTracks: () => [{ stop: stopClean }], getAudioTracks: () => [] };
    const stopClean = vi.fn();
    echoFree.echoFreeMic.mockResolvedValueOnce(clean);
    const mic = await openMic(handlers);
    expect(stop).toHaveBeenCalledTimes(1);
    expect(echoFree.stopEchoFree).not.toHaveBeenCalled();
    mic.close();
    expect(stopClean).toHaveBeenCalledTimes(1);
    expect(echoFree.stopEchoFree).toHaveBeenCalledTimes(1);
    device({ audioWorklet: { addModule: () => Promise.reject(new Error('no')) } });
    echoFree.echoFreeMic.mockResolvedValueOnce(clean);
    await expect(openMic(handlers)).rejects.toMatchObject({ code: 'mic-unavailable' });
    expect(echoFree.stopEchoFree).toHaveBeenCalledTimes(2);
  });

  it('listens at the rate of the device when the browser refuses another one', async () => {
    const { rates, port } = device({
      createMediaStreamSource(this: { sampleRate: number }) {
        if (this.sampleRate !== 48000) throw new DOMException('different sample-rate', 'NotSupportedError');
        return { connect: vi.fn() };
      },
    });
    const mic = await openMic(handlers);
    expect(rates).toEqual([16000, undefined]);
    mic.startCapture(320);
    const done = mic.stopCapture();
    port.onmessage?.({ data: { pcm: new Float32Array([1]), done: true } });
    expect((await done).rate).toBe(48000);
  });

  it('gives what it has when the audio thread does not answer, and goes on', async () => {
    vi.useFakeTimers();
    try {
      const { port } = device({});
      const mic = await openMic(handlers);
      mic.startCapture(320);
      port.onmessage?.({ data: { pcm: new Float32Array([1]) } });
      const first = mic.stopCapture();
      await vi.advanceTimersByTimeAsync(STOP_MS);
      expect((await first).pcm).toEqual(new Float32Array([1]));
      port.onmessage?.({ data: { done: true } });
      mic.startCapture(320);
      const second = mic.stopCapture();
      port.onmessage?.({ data: { pcm: new Float32Array([2]), done: true } });
      expect((await second).pcm).toEqual(new Float32Array([2]));
    } finally {
      vi.useRealTimers();
    }
  });

  it('keeps both halves apart when a new capture starts before the last one is delivered', async () => {
    const { port } = device({});
    const mic = await openMic(handlers);
    mic.startCapture(320);
    port.onmessage?.({ data: { pcm: new Float32Array([1]) } });
    const first = mic.stopCapture();
    mic.startCapture(320);
    port.onmessage?.({ data: { pcm: new Float32Array([2]), done: true } });
    port.onmessage?.({ data: { pcm: new Float32Array([3]) } });
    const second = mic.stopCapture();
    port.onmessage?.({ data: { pcm: new Float32Array([4]), done: true } });
    expect((await first).pcm).toEqual(new Float32Array([1, 2]));
    expect((await second).pcm).toEqual(new Float32Array([3, 4]));
  });

  it('gives what it recorded when a closing microphone never answers', async () => {
    vi.useFakeTimers();
    try {
      const { port } = device({});
      const mic = await openMic(handlers);
      mic.startCapture(320);
      port.onmessage?.({ data: { pcm: new Float32Array([1]) } });
      const done = mic.stopCapture();
      mic.close();
      mic.close();
      await vi.advanceTimersByTimeAsync(LAST_WORDS_MS);
      expect((await done).pcm).toEqual(new Float32Array([1]));
    } finally {
      vi.useRealTimers();
    }
  });

  it('refuses a suspended audio context instead of listening deaf', async () => {
    const stop = vi.fn();
    vi.stubGlobal('AudioWorkletNode', class {});
    vi.stubGlobal('navigator', { mediaDevices: { getUserMedia: vi.fn().mockResolvedValue({ getTracks: () => [{ stop }] }) } });
    vi.stubGlobal(
      'AudioContext',
      class {
        state = 'suspended';
        audioWorklet = { addModule: () => Promise.resolve() };
        resume = () => Promise.resolve();
        close = () => Promise.resolve();
      },
    );
    URL.createObjectURL = vi.fn(() => 'blob:x');
    URL.revokeObjectURL = vi.fn();
    await expect(openMic(handlers)).rejects.toMatchObject({ code: 'mic-blocked' });
    expect(stop).toHaveBeenCalled();
  });

  it('streams frames, captures an utterance and releases everything on close', async () => {
    const stop = vi.fn();
    let ended: () => void = () => {};
    const track = { stop, addEventListener: (_: string, f: () => void) => (ended = f) };
    const posted: unknown[] = [];
    const port: { onmessage: ((e: { data: unknown }) => void) | null; postMessage: (m: unknown) => void } = { onmessage: null, postMessage: (m) => posted.push(m) };
    vi.stubGlobal(
      'AudioWorkletNode',
      class {
        port = port;
        disconnect = vi.fn();
      },
    );
    vi.stubGlobal('navigator', { mediaDevices: { getUserMedia: vi.fn().mockResolvedValue({ getTracks: () => [track], getAudioTracks: () => [track] }) } });
    const close = vi.fn(() => Promise.resolve());
    vi.stubGlobal(
      'AudioContext',
      class {
        state = 'running';
        sampleRate = 16000;
        audioWorklet = { addModule: () => Promise.resolve() };
        resume = () => Promise.resolve();
        createMediaStreamSource = () => ({ connect: vi.fn() });
        close = close;
      },
    );
    URL.createObjectURL = vi.fn(() => 'blob:x');
    URL.revokeObjectURL = vi.fn();
    const h = { onFrames: vi.fn(), onLost: vi.fn() };
    const mic = await openMic(h);
    port.onmessage?.({ data: { rms: [0.1, 0.2] } });
    expect(h.onFrames).toHaveBeenCalledWith([0.1, 0.2]);
    mic.startCapture(320);
    expect(posted).toContain(16);
    port.onmessage?.({ data: { pcm: new Float32Array([1, 2]) } });
    const done = mic.stopCapture();
    expect(posted).toContain('stop');
    port.onmessage?.({ data: { pcm: new Float32Array([3]), done: true } });
    expect(await done).toEqual({ pcm: new Float32Array([1, 2, 3]), rate: 16000 });
    mic.startCapture(320);
    port.onmessage?.({ data: { pcm: new Float32Array([4]) } });
    const pendingStop = mic.stopCapture();
    ended();
    expect(h.onLost).toHaveBeenCalledTimes(1);
    mic.close();
    expect(stop).toHaveBeenCalled();
    expect(close).not.toHaveBeenCalled();
    port.onmessage?.({ data: { rms: [0.5] } });
    expect(h.onFrames).toHaveBeenCalledTimes(1);
    port.onmessage?.({ data: { pcm: new Float32Array([5]), done: true } });
    expect((await pendingStop).pcm).toEqual(new Float32Array([4, 5]));
    ended();
    expect(h.onLost).toHaveBeenCalledTimes(1);
    expect(stop).toHaveBeenCalled();
    expect(close).toHaveBeenCalled();
  });
});
