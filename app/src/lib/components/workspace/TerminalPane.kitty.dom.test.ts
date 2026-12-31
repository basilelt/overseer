// @vitest-environment happy-dom
import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import { settings } from '../../settings/settings.svelte';

const tap = vi.fn();
const write = vi.fn();
const attachTerm = vi.fn(() => ({ write, close() {}, resize() {} }));
const notify = vi.fn();
const copyText = vi.fn(async () => {});
const conn: Record<string, unknown> = { target: { kind: 'local' } };
const selectionManager: { copyToClipboard?: (text: string) => void } = {};
let typed: (data: string) => void = () => {};
const drawn = vi.fn<(bytes: Uint8Array) => void>();
const release = vi.fn();

vi.mock('../../terminal/terminal', () => {
  const Terminal = function () {
    return new Proxy({ cols: 80, rows: 24, selectionManager, write: (b: Uint8Array) => drawn(b), onData: (cb: typeof typed) => ((typed = cb), { dispose() {} }) }, { get: (t: Record<string, unknown>, k: string) => (k in t ? t[k] : () => ({ dispose() {} })) });
  };
  const FitAddon = function () {
    return { proposeDimensions: () => ({ cols: 80, rows: 24 }) };
  };
  return {
    loadGhostty: async () => ({ mod: { Terminal, FitAddon }, ghostty: {}, scheduler: { watch: () => () => {}, release: () => release(), hold: () => {}, request: () => {} }, tapKitty: tap }),
    termTheme: () => ({}),
  };
});
vi.mock('../../state.svelte', () => ({ app: { data: { terms: [] }, get conn() { return conn; }, requireClient: () => ({ attachTerm }), client: null, copyText: (...a: []) => copyText(...a), notify: (...a: unknown[]) => notify(...a), openUrl: () => {} } }));
vi.mock('../../theme/fonts', async (orig) => ({ ...(await orig<object>()), loadFonts: async () => {} }));

import TerminalPane from './TerminalPane.svelte';

let comp: Record<string, unknown> | null = null;
afterEach(() => {
  if (comp) unmount(comp);
  comp = null;
  document.body.innerHTML = '';
  settings.kittyGraphics = false;
  tap.mockReset();
  attachTerm.mockClear();
  write.mockClear();
  drawn.mockReset();
  release.mockClear();
  notify.mockClear();
  vi.useRealTimers();
  delete conn.version;
  delete conn.server;
});

async function open() {
  comp = mount(TerminalPane, { target: document.body, props: { termId: 't1', focused: true } });
  flushSync();
  await vi.waitFor(() => expect(attachTerm).toHaveBeenCalled());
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

  it('tells the image code when the history ends, and lets go of what it holds when the link drops', async () => {
    const flush = vi.fn();
    tap.mockResolvedValue({ off() {}, reset() {}, dispose() {}, flush });
    settings.kittyGraphics = true;
    await open();
    const [, data, closed, replay] = attachTerm.mock.calls[0] as unknown as [string, (b: Uint8Array) => void, () => void, (n: number) => void];
    const host = tap.mock.calls[0][1] as { more(): boolean | undefined; replaying(): boolean };
    await vi.waitFor(() => expect(host.replaying()).toBe(false));
    replay(10);
    data(new Uint8Array(6));
    expect([host.more(), host.replaying()]).toEqual([true, true]);
    data(new Uint8Array(4));
    expect(host.more()).toBe(false);
    closed();
    await vi.waitFor(() => expect(flush).toHaveBeenCalled());
  });

  it('still opens the terminal when the image code cannot be loaded, says so, and tries again', async () => {
    tap.mockRejectedValue(new Error('no chunk'));
    settings.kittyGraphics = true;
    await open();
    expect(notify).toHaveBeenCalledWith('no chunk', 'error');
    settings.kittyGraphics = false;
    flushSync();
    settings.kittyGraphics = true;
    flushSync();
    await vi.waitFor(() => expect(tap).toHaveBeenCalledTimes(2));
  });
});

describe('TerminalPane terminal reports', () => {
  it.each([
    ['0.40.4', undefined, true],
    ['1.0.0', undefined, false],
    ['1.0.0', { running: '0.40.4' }, true],
  ])('with app server %s and running server %j the terminal answers a status query: %s', async (version, server, answers) => {
    Object.assign(conn, { version, server });
    await open();
    await vi.waitFor(() => {
      write.mockClear();
      typed('x\x1b[0n');
      expect(write.mock.calls.map(([d]) => d).join('')).toBe(answers ? 'x\x1b[0n' : 'x');
    });
  });
});

describe('TerminalPane replay', () => {
  type Attach = [string, (b: Uint8Array) => void, () => void, (n: number) => void];
  const conn = { write, close() {}, resize() {} };

  it('answers a query that arrives in the same chunk as the end of the history', async () => {
    await open();
    const [, data, , replay] = attachTerm.mock.calls[0] as unknown as Attach;
    drawn.mockImplementation(() => typed('\x1b[24;1R'));
    await vi.waitFor(() => {
      write.mockClear();
      drawn.mockClear();
      replay(10);
      data(new Uint8Array(15));
      expect(drawn.mock.calls.map(([b]) => b.length)).toEqual([10, 5]);
    });
    expect(write.mock.calls).toEqual([['\x1b[24;1R']]);
  });

  it.each([
    ['before', true],
    ['after', false],
  ])('keeps the paints held through a pause when the size comes %s the link is up', async (_, first) => {
    vi.useFakeTimers();
    attachTerm.mockImplementationOnce(((...[, , , replay]: Attach) => {
      if (first) replay(10);
      return conn;
    }) as never);
    await open();
    const [, data, , replay] = attachTerm.mock.calls[0] as unknown as Attach;
    if (!first) replay(10);
    release.mockClear();
    await vi.advanceTimersByTimeAsync(300);
    expect(release).not.toHaveBeenCalled();
    data(new Uint8Array(10));
    expect(release).toHaveBeenCalledTimes(1);
  });
});

describe('TerminalPane selection', () => {
  it('hands the text of a mouse selection to the copy that reports failures', async () => {
    selectionManager.copyToClipboard = () => {};
    await open();
    selectionManager.copyToClipboard!('picked');
    expect(copyText).toHaveBeenCalledWith('picked');
  });
});
