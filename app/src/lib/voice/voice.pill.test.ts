import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const h = vi.hoisted(() => ({ mount: vi.fn(() => ({ id: 'pill' })), unmount: vi.fn(), fail: false, notify: vi.fn() }));

vi.mock('svelte', async (orig) => ({ ...(await orig<typeof import('svelte')>()), mount: h.mount, unmount: h.unmount }));
vi.mock('../components/voice/VoicePill.svelte', () => ({
  get default() {
    if (h.fail) throw new Error('chunk');
    return {};
  },
}));
vi.mock('../state.svelte', () => ({ app: { notify: h.notify, selected: null, data: { lines: [] }, api: {}, onChange: () => () => {}, onChat: () => () => {} } }));
vi.mock('../presence', () => ({ presence: () => ({ visible: true, focused: true }), onPresence: () => () => {} }));
vi.mock('./mic', () => ({ openMic: vi.fn(async () => ({ startCapture() {}, stopCapture() {}, close() {} })) }));

const tick = () => new Promise((r) => setTimeout(r, 0));

beforeEach(() => vi.stubGlobal('webkitSpeechRecognition', class {}));

afterEach(async () => {
  h.fail = false;
  vi.unstubAllGlobals();
  const { voice } = await import('./voice.svelte');
  voice.stop();
  vi.clearAllMocks();
});

describe('voice pill mounting', () => {
  it('mounts the pill once voice is on and unmounts it when voice stops', async () => {
    vi.stubGlobal('document', { body: {} });
    const { voice } = await import('./voice.svelte');
    voice.start();
    await tick();
    await tick();
    expect(h.mount).toHaveBeenCalledTimes(1);
    voice.stop();
    expect(h.unmount).toHaveBeenCalledTimes(1);
  });

  it('does not mount when voice was stopped while the pill chunk loaded', async () => {
    vi.stubGlobal('document', { body: {} });
    const { voice } = await import('./voice.svelte');
    voice.start();
    voice.stop();
    await tick();
    await tick();
    expect(h.mount).not.toHaveBeenCalled();
  });

  it('shows an error with a retry when the pill chunk fails to load, and the retry mounts it', async () => {
    vi.stubGlobal('document', { body: {} });
    const { voice } = await import('./voice.svelte');
    h.fail = true;
    voice.start();
    await tick();
    await tick();
    expect(h.mount).not.toHaveBeenCalled();
    expect(h.notify).toHaveBeenCalledTimes(1);
    const [, kind, action] = h.notify.mock.calls[0] as unknown as [string, string, { label: string; run: () => void }];
    expect(kind).toBe('error');
    h.fail = false;
    action.run();
    await tick();
    await tick();
    expect(h.mount).toHaveBeenCalledTimes(1);
  });

  it('does nothing without a document', async () => {
    const { voice } = await import('./voice.svelte');
    voice.start();
    await tick();
    expect(h.mount).not.toHaveBeenCalled();
  });

  it('opens the microphone only after the pill is on screen, so the permission prompt finds the wait state painted', async () => {
    vi.stubGlobal('document', { body: {} });
    const order: string[] = [];
    h.mount.mockImplementationOnce((() => (order.push('mount'), { id: 'pill' })) as never);
    const { openMic } = await import('./mic');
    (openMic as ReturnType<typeof vi.fn>).mockImplementationOnce((async () => (order.push('open'), { startCapture() {}, stopCapture() {}, close() {} })) as never);
    const { voice } = await import('./voice.svelte');
    voice.start();
    await tick();
    await tick();
    await tick();
    expect(order).toEqual(['mount', 'open']);
  });

  it('waits at most a moment for a frame before opening the microphone', async () => {
    vi.stubGlobal('document', { body: {} });
    const { openMic } = await import('./mic');
    const { voice } = await import('./voice.svelte');
    vi.useFakeTimers();
    vi.stubGlobal('requestAnimationFrame', () => 0);
    try {
      voice.start();
      await vi.advanceTimersByTimeAsync(50);
      expect(openMic).not.toHaveBeenCalled();
      await vi.advanceTimersByTimeAsync(100);
      expect(openMic).toHaveBeenCalledTimes(1);
    } finally {
      vi.useRealTimers();
    }
  });

  it('opens the microphone at once where there is no frame callback', async () => {
    vi.stubGlobal('document', { body: {} });
    vi.stubGlobal('requestAnimationFrame', undefined);
    const { openMic } = await import('./mic');
    const { voice } = await import('./voice.svelte');
    voice.start();
    await tick();
    await tick();
    expect(openMic).toHaveBeenCalledTimes(1);
  });
});
