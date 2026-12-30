import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const enc = new TextEncoder();
const dec = new TextDecoder();
const rgba = btoa('\x01'.repeat(16 * 32 * 4));
const image = `\x1b_Ga=T,f=32,s=16,v=32,i=1,q=2;${rgba}\x1b\\`;
const MARK = String.fromCodePoint(0x10fffc);

const invalidate = vi.fn();

async function rig(on: boolean, phone = false, own = true) {
  vi.resetModules();
  vi.doMock('./terminal', () => ({ loadGhostty: async () => ({ mod: {}, scheduler: { invalidate } }) }));
  vi.doMock('../mobile/ui.svelte', () => ({ isPhone: () => phone }));
  vi.stubGlobal('localStorage', { getItem: () => JSON.stringify({ kittyGraphics: on }), setItem() {}, removeItem() {} });
  const { settings } = await import('../settings/settings.svelte');
  const { attachKitty } = await import('./kittyfeed');
  const out: (string | Uint8Array)[] = [];
  const tm = { cols: 80, renderer: { metrics: { width: 8, height: 16 } }, wasmTerm: { getCursor: () => ({ x: 0 }) }, write: (d: string | Uint8Array) => void out.push(d) };
  const changed = vi.fn();
  const reply = vi.fn();
  const tap = await attachKitty(tm, own ? { reply, replaying: () => false, changed } : { reply, replaying: () => false });
  const text = () => out.map((c) => (typeof c === 'string' ? c : dec.decode(c))).join('');
  return { tm, tap, out, text, changed, reply, settings };
}

beforeEach(() => {
  vi.stubGlobal('createImageBitmap', async () => ({ width: 16, height: 32, close() {} }));
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.doUnmock('./terminal');
  vi.doUnmock('../mobile/ui.svelte');
  invalidate.mockReset();
});

describe('attachKitty', () => {
  it('repaints through the frame scheduler by default', async () => {
    const r = await rig(true, false, false);
    r.tm.write(enc.encode(image));
    await vi.waitFor(() => expect(invalidate).toHaveBeenCalledWith(r.tm));
  });

  it('never paints from the buffer of a terminal that was reset meanwhile', async () => {
    const r = await rig(true);
    const { installKittyImages, RESCAN_MS } = await import('./kittypaint');
    const mod = { CanvasRenderer: { prototype: { render() {} } } };
    installKittyImages(mod);
    const old = { ...r.tm.wasmTerm, getDimensions: vi.fn(() => ({ cols: 80, rows: 1 })), getLine: () => null };
    r.tm.wasmTerm = old;
    r.tm.write(enc.encode(image));
    vi.useFakeTimers();
    try {
      const render = () => (mod.CanvasRenderer.prototype.render as (...a: unknown[]) => void).call(r.tm.renderer, old, false, 0, null);
      render();
      render();
      expect(vi.getTimerCount()).toBe(1);
      old.getDimensions.mockClear();
      r.tm.wasmTerm = { ...old };
      r.tm.write(enc.encode(image));
      vi.advanceTimersByTime(RESCAN_MS);
      expect(old.getDimensions).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });

  it('passes output straight through when the option is off', async () => {
    const r = await rig(false);
    const bytes = enc.encode(`a${image}b`);
    r.tm.write(bytes);
    expect(r.out).toEqual([bytes]);
  });

  it('copies marker cells as blanks and restores the copy hook on dispose', async () => {
    const r = await rig(true);
    const copy = vi.fn();
    const sm = { copyToClipboard: copy };
    const tm = { ...r.tm, selectionManager: sm } as typeof r.tm & { selectionManager: typeof sm };
    vi.resetModules();
    const { attachKitty } = await import('./kittyfeed');
    const tap = await attachKitty(tm, { reply: vi.fn(), replaying: () => false });
    sm.copyToClipboard(`a${MARK}${MARK}b`);
    expect(copy).toHaveBeenCalledWith('a  b');
    tap.dispose();
    expect(sm.copyToClipboard).toBe(copy);
  });

  it('blanks marker cells in getSelection and restores it on dispose', async () => {
    const r = await rig(true);
    const select = vi.fn(() => `a${MARK}${MARK}b`);
    const tm = { ...r.tm, getSelection: select } as typeof r.tm & { getSelection: () => string };
    vi.resetModules();
    const { attachKitty } = await import('./kittyfeed');
    const tap = await attachKitty(tm, { reply: vi.fn(), replaying: () => false });
    expect(tm.getSelection()).toBe('a  b');
    tap.dispose();
    expect(tm.getSelection).toBe(select);
  });

  it('passes text writes through untouched', async () => {
    const r = await rig(true);
    r.tm.write('hello');
    expect(r.out).toEqual(['hello']);
  });

  it('strips an image and reserves its cells when the option is on', async () => {
    const r = await rig(true);
    r.tm.write(enc.encode(`a${image}b`));
    expect(r.text().startsWith('a')).toBe(true);
    expect(r.text()).toContain(MARK);
    expect(r.text()).not.toContain('_G');
  });

  it('uses the smaller limits on a phone', async () => {
    const r = await rig(true, true);
    r.tm.write(enc.encode(image));
    expect(r.text()).toContain(MARK);
  });

  it('clears what was drawn when the option is turned off and repaints once', async () => {
    const r = await rig(true);
    r.tm.write(enc.encode(image));
    await vi.waitFor(() => expect(r.changed).toHaveBeenCalled());
    r.changed.mockClear();
    r.settings.kittyGraphics = false;
    r.tm.write(enc.encode('x'));
    expect(r.changed).toHaveBeenCalledTimes(1);
    r.tm.write(enc.encode('y'));
    expect(r.changed).toHaveBeenCalledTimes(1);
  });

  it('repaints once when it is disposed while an image is shown', async () => {
    const r = await rig(true);
    r.tm.write(enc.encode(image));
    r.changed.mockClear();
    r.tap.dispose();
    expect(r.changed).toHaveBeenCalledTimes(1);
    r.tap.dispose();
    expect(r.changed).toHaveBeenCalledTimes(1);
  });

  it('clears the shown images and keeps the copy blanking when it is switched off', async () => {
    const r = await rig(true);
    r.tm.write(enc.encode(image));
    r.changed.mockClear();
    r.tap.off();
    expect(r.changed).toHaveBeenCalledTimes(1);
    r.tap.off();
    expect(r.changed).toHaveBeenCalledTimes(1);
  });

  it('resets, and puts the original write back on dispose', async () => {
    const r = await rig(true);
    const patched = r.tm.write;
    r.tm.write(enc.encode(image));
    expect(() => r.tap.reset()).not.toThrow();
    r.tap.dispose();
    r.tap.dispose();
    expect(r.tm.write).not.toBe(patched);
  });
});
