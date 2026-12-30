import { afterEach, describe, expect, it, vi } from 'vitest';

const h = vi.hoisted(() => ({ mount: vi.fn(() => ({ id: 'pill' })), unmount: vi.fn(), fail: false }));

vi.mock('svelte', async (orig) => ({ ...(await orig<typeof import('svelte')>()), mount: h.mount, unmount: h.unmount }));
vi.mock('../components/voice/VoicePill.svelte', () => {
  if (h.fail) throw new Error('chunk');
  return { default: {} };
});
vi.mock('../state.svelte', () => ({ app: { selected: null, data: { lines: [] }, api: {}, onChange: () => () => {}, onChat: () => () => {} } }));
vi.mock('../presence', () => ({ presence: () => ({ visible: true, focused: true }), onPresence: () => () => {} }));
vi.mock('./mic', () => ({ openMic: vi.fn(async () => ({ startCapture() {}, stopCapture() {}, discardCapture() {}, close() {} })) }));

const tick = () => new Promise((r) => setTimeout(r, 0));

afterEach(async () => {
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

  it('does nothing without a document', async () => {
    const { voice } = await import('./voice.svelte');
    voice.start();
    await tick();
    expect(h.mount).not.toHaveBeenCalled();
  });
});
