// @vitest-environment happy-dom
import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import { settings } from '../../settings/settings.svelte';

const tap = vi.fn();
const attachTerm = vi.fn(() => ({ write() {}, close() {}, resize() {} }));

vi.mock('../../terminal/terminal', () => {
  const fake = (): unknown => new Proxy(function () {}, { get: (_t, k) => (k === 'then' ? undefined : k === 'cols' || k === 'rows' ? 80 : fake()), apply: () => fake(), construct: () => fake() as object });
  const Terminal = function () {
    return new Proxy({ cols: 80, rows: 24 }, { get: (t: Record<string, unknown>, k: string) => (k in t ? t[k] : () => ({ dispose() {} })) });
  };
  const FitAddon = function () {
    return { proposeDimensions: () => ({ cols: 80, rows: 24 }) };
  };
  return {
    loadGhostty: async () => ({ mod: { Terminal, FitAddon }, ghostty: {}, scheduler: { watch: () => () => {}, release: () => {}, hold: () => {}, request: () => {} }, tapKitty: tap }),
    termTheme: () => ({}),
  };
});
vi.mock('../../state.svelte', () => ({ app: { data: { terms: [] }, conn: { target: { kind: 'local' } }, requireClient: () => ({ attachTerm }), client: null, notify: () => {}, openUrl: () => {} } }));
vi.mock('../../theme/fonts', async (orig) => ({ ...(await orig<object>()), loadFonts: async () => {} }));

import TerminalPane from './TerminalPane.svelte';

let comp: Record<string, unknown> | null = null;
afterEach(() => {
  if (comp) unmount(comp);
  comp = null;
  document.body.innerHTML = '';
  settings.kittyGraphics = false;
  tap.mockReset();
});

async function open() {
  comp = mount(TerminalPane, { target: document.body, props: { termId: 't1', focused: true } });
  flushSync();
  for (let i = 0; i < 20; i++) await Promise.resolve();
  await vi.waitFor(() => expect(true).toBe(true));
}

describe('TerminalPane kitty graphics option', () => {
  it('does not load the image tap while the option is off', async () => {
    settings.kittyGraphics = false;
    await open();
    expect(tap).not.toHaveBeenCalled();
  });

  it('attaches the tap when the option is on', async () => {
    tap.mockResolvedValue({ off() {}, reset() {}, dispose() {} });
    settings.kittyGraphics = true;
    await open();
    await vi.waitFor(() => expect(tap).toHaveBeenCalledTimes(1));
  });
});
