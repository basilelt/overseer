import { afterEach, describe, expect, it, vi } from 'vitest';
import { MicError, micFailure, openMic } from './mic';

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
    await expect(openMic(handlers)).rejects.toMatchObject({ code: 'mic-unavailable' });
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
    mic.startCapture();
    expect(posted).toContain('start');
    port.onmessage?.({ data: { pcm: new Float32Array([1, 2]) } });
    const done = mic.stopCapture();
    expect(posted).toContain('stop');
    port.onmessage?.({ data: { pcm: new Float32Array([3]), done: true } });
    expect(await done).toEqual({ pcm: new Float32Array([1, 2, 3]), rate: 16000 });
    mic.discardCapture();
    port.onmessage?.({ data: { done: true } });
    const pendingStop = mic.stopCapture();
    ended();
    expect(h.onLost).toHaveBeenCalledTimes(1);
    mic.close();
    expect((await pendingStop).pcm.length).toBe(0);
    ended();
    expect(h.onLost).toHaveBeenCalledTimes(1);
    expect(stop).toHaveBeenCalled();
    expect(close).toHaveBeenCalled();
  });
});
