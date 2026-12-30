import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import * as CMD from './daemon/tauri-commands';
import { nativeBrowser, nativePage } from './browser';

const invoke = vi.hoisted(() => vi.fn());

vi.mock('@tauri-apps/api/core', () => ({
  invoke,
  Channel: class {
    onmessage: unknown = null;
  },
}));

const b = { x: 1, y: 2, width: 3, height: 4 };

beforeEach(() => invoke.mockResolvedValue(undefined));
afterEach(() => invoke.mockReset());

describe('nativeBrowser', () => {
  it('opens the page with its bounds and forwards navigation events to the callback', async () => {
    const onNav = vi.fn();
    await nativeBrowser.open('https://a.b', b, onNav);
    const [cmd, args] = invoke.mock.calls[0];
    expect(cmd).toBe(CMD.browserOpen);
    expect(args).toMatchObject({ url: 'https://a.b', ...b });
    expect(args.onNav.onmessage).toBe(onNav);
  });

  it.each([
    ['bounds', [b], CMD.browserBounds, b],
    ['navigate', ['https://a.b'], CMD.browserNavigate, { url: 'https://a.b' }],
    ['back', [], CMD.browserBack, undefined],
    ['forward', [], CMD.browserForward, undefined],
    ['reload', [], CMD.browserReload, undefined],
    ['hide', [], CMD.browserHide, undefined],
    ['show', [], CMD.browserShow, undefined],
    ['external', ['https://a.b'], CMD.openExternal, { url: 'https://a.b' }],
  ] as const)('%s calls its command', async (name, args, cmd, payload) => {
    await (nativeBrowser[name] as (...a: unknown[]) => Promise<unknown>)(...args);
    expect(invoke).toHaveBeenCalledWith(...(payload === undefined ? [cmd] : [cmd, payload]));
  });

  it('rejects when the command fails', async () => {
    invoke.mockRejectedValue(new Error('no webview'));
    await expect(nativeBrowser.reload()).rejects.toThrow('no webview');
  });
});

describe('nativePage', () => {
  it('opens a page under its id and forwards navigation events', async () => {
    const onNav = vi.fn();
    await nativePage.open('p1', 'https://a.b', b, onNav);
    const [cmd, args] = invoke.mock.calls[0];
    expect(cmd).toBe(CMD.browserOpen);
    expect(args).toMatchObject({ id: 'p1', url: 'https://a.b', ...b });
    expect(args.onNav.onmessage).toBe(onNav);
  });

  it('sets the bounds and then shows the page', async () => {
    await nativePage.show('p1', b);
    expect(invoke.mock.calls).toEqual([
      [CMD.browserBounds, { id: 'p1', ...b }],
      [CMD.browserShow, { id: 'p1' }],
    ]);
  });

  it('does not show a page whose bounds failed', async () => {
    invoke.mockRejectedValueOnce(new Error('gone'));
    await expect(nativePage.show('p1', b)).rejects.toThrow('gone');
    expect(invoke).toHaveBeenCalledOnce();
  });

  it.each([
    ['bounds', ['p1', b], CMD.browserBounds, { id: 'p1', ...b }],
    ['navigate', ['p1', 'https://a.b'], CMD.browserNavigate, { id: 'p1', url: 'https://a.b' }],
    ['back', ['p1'], CMD.browserBack, { id: 'p1' }],
    ['forward', ['p1'], CMD.browserForward, { id: 'p1' }],
    ['reload', ['p1'], CMD.browserReload, { id: 'p1' }],
    ['hide', ['p1'], CMD.browserHide, { id: 'p1' }],
    ['close', ['p1'], CMD.browserClose, { id: 'p1' }],
  ] as const)('%s calls its command with the page id', async (name, args, cmd, payload) => {
    await (nativePage[name] as (...a: unknown[]) => Promise<unknown>)(...args);
    expect(invoke).toHaveBeenCalledWith(cmd, payload);
  });

  it('resets every page', async () => {
    await nativePage.reset();
    expect(invoke).toHaveBeenCalledWith(CMD.browserPagesReset);
  });
});
