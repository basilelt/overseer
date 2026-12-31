// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import ExtensionsDialog from './ExtensionsDialog.svelte';
import { MockExtensions } from '../../extensions/mock';
import { reloadExtensions } from '../../extensions/extensions.svelte';
import { app } from '../../state.svelte';

vi.mock('../ui/Modal.svelte', async () => ({ default: (await import('../../../test/ModalStub.svelte')).default }));
vi.mock('../../state.svelte', () => ({ app: { requireClient: () => null, notify: () => {}, overlayArg: null as string | null } }));

describe('ExtensionsDialog in a DOM', () => {
  let comp: Record<string, unknown> | null = null;
  let mock: MockExtensions;
  let client: { request: (m: string, p: string, b?: unknown) => Promise<unknown> };

  const button = (label: string) => [...document.querySelectorAll('button')].find((b) => b.textContent?.trim() === label) as HTMLButtonElement | undefined;

  beforeEach(async () => {
    mock = new MockExtensions(() => {});
    client = { request: async (m, p, b) => mock.route(m, p, b) };
    vi.spyOn(app, 'requireClient').mockReturnValue(client as never);
    vi.spyOn(app, 'notify').mockImplementation(() => {});
    await reloadExtensions(client as never);
    comp = mount(ExtensionsDialog, { target: document.body, props: { onclose: () => {} } });
    flushSync();
  });

  afterEach(() => {
    if (comp) unmount(comp);
    comp = null;
    vi.restoreAllMocks();
    document.body.innerHTML = '';
  });

  it('shows the empty hint with commands in code and no raw backticks', async () => {
    button('Remove')!.click();
    flushSync();
    button('Remove for good?')!.click();
    await vi.waitFor(() => expect(document.querySelector('.empty')).not.toBeNull());
    const hint = document.querySelector('.empty')!;
    expect(hint.textContent).not.toContain('`');
    expect([...hint.querySelectorAll('code')].map((c) => c.textContent)).toEqual(['overseer ext new <name>', 'overseer ext install']);
  });

  it('lists the installed extension with its state', () => {
    expect(document.body.textContent).toContain('Hello');
    expect(button('Enable')).toBeDefined();
  });

  it('asks for the capabilities before enabling, and Cancel backs out', async () => {
    button('Enable')!.click();
    flushSync();
    expect(document.querySelector('.grant')).not.toBeNull();
    button('Cancel')!.click();
    flushSync();
    expect(document.querySelector('.grant')).toBeNull();
    button('Enable')!.click();
    flushSync();
    const confirm = document.querySelector('.grant .btn.primary') as HTMLButtonElement;
    confirm.click();
    await vi.waitFor(() => expect(button('Disable')).toBeDefined());
  });

  it('names the events in the approval box', () => {
    button('Enable')!.click();
    flushSync();
    const items = [...document.querySelectorAll('.grant .caps li')].map((li) => li.textContent);
    expect(items).toEqual([
      'show notifications',
      'read your sessions',
      'follow what happens in Overseer (tasks, messages, reviews, workspaces, terminals)',
      'receive these events as they happen: workspace.*',
    ]);
  });

  it('says what an extension newly asks for until it is approved', async () => {
    const waiting = { needsApproval: true, newAccess: ['events.read'] };
    const request = client.request;
    client.request = async (m, p, b) => {
      const v = await request(m, p, b);
      return m === 'GET' ? (v as object[]).map((e) => ({ ...e, ...waiting })) : v;
    };
    await reloadExtensions(client as never);
    flushSync();
    expect(document.body.textContent).toContain('It is off until you approve what it now also asks for:');
    expect([...document.querySelectorAll('.caps li')].map((li) => li.textContent)).toEqual(['follow what happens in Overseer (tasks, messages, reviews, workspaces, terminals)', 'receive these events as they happen: workspace.*']);
    expect(button('Keep off')).toBeDefined();
    const off = vi.fn();
    client.request = async (m, p, b) => (off(m, p), request(m, p, b));
    button('Keep off')!.click();
    await vi.waitFor(() => expect(button('Keep off')).toBeUndefined());
    expect(off).toHaveBeenCalledWith('POST', '/v1/extensions/hello/disable');
    await vi.waitFor(() => expect(button('Enable')!.disabled).toBe(false));
    button('Enable')!.click();
    flushSync();
    (document.querySelector('.grant .btn.primary') as HTMLButtonElement).click();
    await vi.waitFor(() => expect(button('Disable')).toBeDefined());
    expect(document.body.textContent).not.toContain('now also asks for');
  });

  it('refuses to approve access that changed since it was shown, and shows the new list', async () => {
    button('Enable')!.click();
    flushSync();
    await vi.waitFor(() => expect(document.querySelectorAll('.grant .caps li')).toHaveLength(4));
    const info = (mock as unknown as { list: { info: { capabilities: string[]; events: string[] } }[] }).list[0].info;
    info.capabilities = ['notify'];
    info.events = [];
    (document.querySelector('.grant .btn.primary') as HTMLButtonElement).click();
    await vi.waitFor(() => expect(document.querySelector('[role="alert"]')?.textContent).toContain('has changed'));
    await vi.waitFor(() => expect([...document.querySelectorAll('.grant .caps li')].map((li) => li.textContent)).toEqual(['show notifications']));
    expect(button('Disable')).toBeUndefined();
  });

  it('removes an extension only after the confirmation click', async () => {
    button('Remove')!.click();
    flushSync();
    expect(document.body.textContent).toContain('Hello');
    (document.querySelector('.btn.danger') as HTMLButtonElement).click();
    await vi.waitFor(() => expect(document.querySelector('li .head')).toBeNull());
  });

  const type = (path: string) => {
    const input = document.querySelector('.install input') as HTMLInputElement;
    input.value = path;
    input.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();
  };
  const tick = () => document.querySelector<HTMLInputElement>('.replace input[type="checkbox"]');
  const ask = async (path: string) => {
    type(path);
    (document.querySelector('.install button') as HTMLButtonElement).click();
    await vi.waitFor(() => expect(button('Replace')?.disabled).toBe(false));
  };
  const addNote = async () => {
    await client.request('POST', '/v1/extensions/hello/enable');
    await client.request('POST', '/v1/extensions/hello/panels/main/action', { action: 'add', inputs: { note: 'milk' } });
  };

  it('asks before replacing an extension, and Cancel or another path backs out', async () => {
    const sent = vi.spyOn(client, 'request');
    await ask('/a/hello');
    expect(document.querySelector('.replace')?.textContent).toContain('Replace Hello 0.1.0?');
    expect(document.querySelector('.replace')?.textContent).toContain('from /a/hello');
    expect(document.querySelector('[role="alert"]')).toBeNull();
    expect(tick()).toBeNull();
    button('Cancel')!.click();
    flushSync();
    expect(document.querySelector('.replace')).toBeNull();
    await ask('/a/hello');
    type('/b/hello');
    expect(document.querySelector('.replace')).toBeNull();
    expect(sent.mock.calls.filter(([, , b]) => (b as { replace?: boolean })?.replace)).toEqual([]);
  });

  it('offers to delete the data, ticked when the extension comes from another folder', async () => {
    const sent = vi.spyOn(client, 'request');
    await addNote();
    await ask('/a/hello');
    expect(tick()!.checked).toBe(false);
    button('Replace')!.click();
    await vi.waitFor(() => expect(app.notify).toHaveBeenCalled());
    expect(sent).toHaveBeenCalledWith('POST', '/v1/extensions/install', { path: '/a/hello', replace: true, id: 'hello', keepData: true, shown: expect.any(String) });
    expect(document.querySelector('.replace')).toBeNull();
    await vi.waitFor(() => expect(button('Enable')?.disabled).toBe(false));
    await ask('/b/hello');
    expect(document.querySelector('.replace')?.textContent).toContain('Installed from: /a/hello');
    expect(tick()!.checked).toBe(true);
    button('Replace')!.click();
    await vi.waitFor(() => expect(sent).toHaveBeenCalledWith('POST', '/v1/extensions/install', { path: '/b/hello', replace: true, id: 'hello', keepData: false, shown: expect.any(String) }));
  });

  it('asks again when the extension changed since the question', async () => {
    await ask('/a/hello');
    expect(document.querySelector('.replace [role="alert"]')).toBeNull();
    await client.request('POST', '/v1/extensions/install', { path: '/b/hello', replace: true });
    button('Replace')!.click();
    await vi.waitFor(() => expect(document.querySelector('.replace [role="alert"]')?.textContent).toContain('changed since you were asked'));
    expect(document.querySelector('.replace')?.textContent).toContain('Installed from: /b/hello');
    expect(app.notify).not.toHaveBeenCalled();
    await vi.waitFor(() => expect(button('Replace')?.disabled).toBe(false));
    button('Replace')!.click();
    await vi.waitFor(() => expect(app.notify).toHaveBeenCalled());
  });

  it('keeps the choice about the data when it asks again', async () => {
    await addNote();
    await client.request('POST', '/v1/extensions/install', { path: '/a/hello', replace: true, keepData: true });
    await ask('/b/hello');
    expect(tick()!.checked).toBe(true);
    tick()!.click();
    await client.request('POST', '/v1/extensions/install', { path: '/a/hello', replace: true, keepData: true });
    button('Replace')!.click();
    await vi.waitFor(() => expect(document.querySelector('.replace [role="alert"]')).not.toBeNull());
    expect(tick()!.checked).toBe(false);
    await vi.waitFor(() => expect(button('Cancel')?.disabled).toBeFalsy());
    button('Cancel')!.click();
    await ask('/b/hello');
    expect(tick()!.checked).toBe(true);
  });

  it('follows the new default about the data when the user left it alone', async () => {
    await addNote();
    await ask('/b/hello');
    expect(tick()!.checked).toBe(false);
    await client.request('POST', '/v1/extensions/install', { path: '/a/hello', replace: true, keepData: true });
    button('Replace')!.click();
    await vi.waitFor(() => expect(document.querySelector('.replace [role="alert"]')).not.toBeNull());
    expect(tick()!.checked).toBe(true);
  });

  it('keeps Install disabled until a path is typed and shows the daemon error', async () => {
    const install = document.querySelector('.install button') as HTMLButtonElement;
    expect(install.disabled).toBe(true);
    const input = document.querySelector('.install input') as HTMLInputElement;
    input.value = '/nowhere';
    input.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();
    expect(install.disabled).toBe(false);
    install.click();
    await vi.waitFor(() => expect(document.querySelector('[role="alert"]')?.textContent).toContain('does not exist'));
  });
});
