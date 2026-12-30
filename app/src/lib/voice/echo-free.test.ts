import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { APPEAR_MS, echoFreeMic, lookAgain, stopEchoFree } from './echo-free';

const invoke = vi.hoisted(() => vi.fn());
vi.mock('@tauri-apps/api/core', () => ({ invoke }));

const LABEL = 'Overseer echo-free microphone 2';
const stream = {} as MediaStream;
const plain = { kind: 'audioinput', label: 'Webcam', deviceId: 'a' };
const old = { kind: 'audioinput', label: 'Overseer echo-free microphone 1', deviceId: 'c' };
const clean = { kind: 'audioinput', label: LABEL, deviceId: 'b' };

function devices(...lists: object[][]) {
  return { enumerateDevices: vi.fn(async () => (lists.length > 1 ? lists.shift() : lists[0])), getUserMedia: vi.fn(async () => stream) } as unknown as MediaDevices;
}

beforeEach(() => {
  vi.useFakeTimers();
  vi.stubGlobal('window', { __TAURI_INTERNALS__: {} });
  invoke.mockResolvedValue(LABEL);
});

afterEach(() => {
  lookAgain();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.clearAllMocks();
});

describe('echoFreeMic', () => {
  it('opens the microphone the app sets up, once it appears', async () => {
    const md = devices([plain, old], [plain, old], [plain, clean]);
    const got = echoFreeMic(md);
    await vi.advanceTimersByTimeAsync(300);
    expect(await got).toBe(stream);
    expect(md.getUserMedia).toHaveBeenCalledWith({ audio: { deviceId: { exact: 'b' }, channelCount: 1 } });
    expect(invoke.mock.calls).toEqual([['voice_echo_free', { on: true }]]);
  });

  it('starts again only once the last stop is done', async () => {
    let stopped = (_: null) => {};
    await echoFreeMic(devices([clean]));
    invoke.mockImplementationOnce(() => new Promise((r) => (stopped = r)));
    stopEchoFree();
    const again = echoFreeMic(devices([clean]));
    await vi.advanceTimersByTimeAsync(0);
    expect(invoke).toHaveBeenCalledTimes(2);
    stopped(null);
    expect(await again).toBe(stream);
    expect(invoke.mock.calls.map(([, a]) => a.on)).toEqual([true, false, true]);
  });

  it('asks nothing in a browser', async () => {
    vi.stubGlobal('window', {});
    expect(await echoFreeMic(devices([clean]))).toBeNull();
    stopEchoFree();
    expect(invoke).not.toHaveBeenCalled();
  });

  it.each([
    ['the system has none', () => invoke.mockResolvedValue(null)],
    ['the app is older', () => invoke.mockRejectedValue(new Error('unknown command'))],
  ])('does not wait, and does not ask again, when %s', async (_why, set) => {
    set();
    const md = devices([plain]);
    expect(await echoFreeMic(md)).toBeNull();
    expect(await echoFreeMic(md)).toBeNull();
    expect(md.enumerateDevices).not.toHaveBeenCalled();
    expect(invoke).toHaveBeenCalledTimes(1);
  });

  it('tries again when voice starts next, a few times', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    for (let i = 0; i < 4; i++) {
      const got = echoFreeMic(devices([plain]));
      await vi.advanceTimersByTimeAsync(APPEAR_MS + 200);
      expect(await got).toBeNull();
    }
    expect(invoke.mock.calls.filter(([, a]) => a.on)).toHaveLength(3);
  });

  it.each([
    ['it never appears', () => devices([plain])],
    ['it cannot be opened', () => Object.assign(devices([clean]), { getUserMedia: vi.fn(async () => Promise.reject(new Error('busy'))) })],
  ])('stops the canceller and keeps the usual microphone when %s', async (_why, make) => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const got = echoFreeMic(make());
    await vi.advanceTimersByTimeAsync(APPEAR_MS + 200);
    expect(await got).toBeNull();
    expect(invoke).toHaveBeenLastCalledWith('voice_echo_free', { on: false });
  });
});
