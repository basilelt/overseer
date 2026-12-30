import { afterEach, describe, expect, it, vi } from 'vitest';

const invoke = vi.hoisted(() => vi.fn());
const tauri = vi.hoisted(() => ({ value: true }));

vi.mock('@tauri-apps/api/core', () => ({ invoke }));
vi.mock('../platform', () => ({ isTauri: () => tauri.value }));

async function load() {
  vi.resetModules();
  return import('./native');
}

afterEach(() => {
  invoke.mockReset();
  tauri.value = true;
});

describe('native bridge', () => {
  it('does nothing and answers null off Android', async () => {
    const { native, setNativeOs, isNativeAndroid } = await load();
    setNativeOs('linux');
    expect(isNativeAndroid()).toBe(false);
    expect(await native.minimize()).toBeNull();
    expect(await native.systemDark()).toBeNull();
    expect(await native.systemBars(true)).toBeNull();
    expect(await native.clipboardImage()).toBeNull();
    expect(invoke).not.toHaveBeenCalled();
  });

  it('is not native Android in a plain browser even when the OS says android', async () => {
    tauri.value = false;
    const { native, setNativeOs, isNativeAndroid } = await load();
    setNativeOs('android');
    expect(isNativeAndroid()).toBe(false);
    expect(await native.minimize()).toBeNull();
  });

  it('calls the Android commands with their arguments', async () => {
    const { native, setNativeOs, isNativeAndroid } = await load();
    const CMD = await import('../daemon/tauri-commands');
    setNativeOs('android');
    expect(isNativeAndroid()).toBe(true);
    invoke.mockResolvedValueOnce(undefined).mockResolvedValueOnce(true).mockResolvedValueOnce(undefined).mockResolvedValueOnce('img');
    await native.minimize();
    expect(await native.systemDark()).toBe(true);
    await native.systemBars(false);
    expect(await native.clipboardImage()).toBe('img');
    expect(invoke.mock.calls).toEqual([[CMD.mobileMinimize, undefined], [CMD.mobileSystemDark, undefined], [CMD.mobileSystemBars, { dark: false }], [CMD.mobileClipboardImage, undefined]]);
  });

  it('propagates a command failure', async () => {
    const { native, setNativeOs } = await load();
    setNativeOs('android');
    invoke.mockRejectedValue(new Error('denied'));
    await expect(native.clipboardImage()).rejects.toThrow('denied');
  });
});
