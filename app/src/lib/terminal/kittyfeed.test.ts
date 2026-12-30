import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const enc = new TextEncoder();
const dec = new TextDecoder();
const rgba = btoa('\x01'.repeat(16 * 32 * 4));
const image = `\x1b_Ga=T,f=32,s=16,v=32,i=1,q=2;${rgba}\x1b\\`;
const MARK = String.fromCodePoint(0x10fffc);

async function rig(on: boolean, phone = false) {
  vi.resetModules();
  vi.stubGlobal('localStorage', { getItem: () => JSON.stringify({ kittyGraphics: on }), setItem() {}, removeItem() {} });
  const { settings } = await import('../settings/settings.svelte');
  const { attachKitty } = await import('./kittyfeed');
  const out: (string | Uint8Array)[] = [];
  const tm = { cols: 80, renderer: { metrics: { width: 8, height: 16 } }, wasmTerm: { getCursor: () => ({ x: 0 }) }, write: (d: string | Uint8Array) => void out.push(d) };
  const changed = vi.fn();
  const reply = vi.fn();
  const tap = await attachKitty(tm, { reply, replaying: () => false, changed, phone });
  const text = () => out.map((c) => (typeof c === 'string' ? c : dec.decode(c))).join('');
  return { tm, tap, out, text, changed, reply, settings };
}

beforeEach(() => {
  vi.stubGlobal('createImageBitmap', async () => ({ width: 16, height: 32, close() {} }));
});
afterEach(() => vi.unstubAllGlobals());

describe('attachKitty', () => {
  it('passes output straight through when the option is off', async () => {
    const r = await rig(false);
    const bytes = enc.encode(`a${image}b`);
    r.tm.write(bytes);
    expect(r.out).toEqual([bytes]);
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
