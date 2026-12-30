// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import ExtensionPanel from './ExtensionPanel.svelte';
import { MockExtensions } from '../../extensions/mock';
import { reloadExtensions } from '../../extensions/extensions.svelte';
import { app } from '../../state.svelte';

vi.mock('../../ports/ports.svelte', () => ({ openExternal: vi.fn() }));
vi.mock('../ui/Modal.svelte', async () => ({ default: (await import('../../../test/ModalStub.svelte')).default }));
vi.mock('../../state.svelte', () => ({ app: { requireClient: () => null, notify: () => {}, overlayArg: null as string | null } }));

describe('ExtensionPanel in a DOM', () => {
  let comp: Record<string, unknown> | null = null;
  let mock: MockExtensions;

  beforeEach(async () => {
    mock = new MockExtensions(() => {});
    const client = { request: async (m: string, p: string, b?: unknown) => mock.route(m, p, b) };
    vi.spyOn(app, 'requireClient').mockReturnValue(client as never);
    await reloadExtensions(client as never);
    await client.request('POST', '/v1/extensions/hello/enable');
    await reloadExtensions(client as never);
    app.overlayArg = 'hello/main';
  });

  afterEach(() => {
    if (comp) unmount(comp);
    comp = null;
    app.overlayArg = null;
    vi.restoreAllMocks();
    document.body.innerHTML = '';
  });

  const open = async () => {
    comp = mount(ExtensionPanel, { target: document.body, props: { onclose: () => {} } });
    await vi.waitFor(() => expect(document.querySelector('h3')).not.toBeNull());
  };

  it('renders the tree the extension answers with', async () => {
    await open();
    expect(document.querySelector('h3')?.textContent).toBe('Hello');
    expect(document.body.textContent).toContain('sessions');
    expect(document.querySelector('input')).not.toBeNull();
  });

  it('submits a typed note through the Add button and shows it in the list', async () => {
    await open();
    const input = document.querySelector('input') as HTMLInputElement;
    input.value = 'buy milk';
    input.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();
    const add = [...document.querySelectorAll('button')].find((b) => b.textContent?.trim() === 'Add') as HTMLButtonElement;
    add.click();
    await vi.waitFor(() => expect([...document.querySelectorAll('li')].map((l) => l.textContent)).toContain('buy milk'));
  });

  it('submits the note when Enter is pressed in the input', async () => {
    await open();
    const input = document.querySelector('input') as HTMLInputElement;
    input.value = 'call mum';
    input.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();
    input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
    await vi.waitFor(() => expect([...document.querySelectorAll('li')].map((l) => l.textContent)).toContain('call mum'));
  });

  it('shows the daemon error when a panel cannot render', async () => {
    app.overlayArg = 'ghost/main';
    comp = mount(ExtensionPanel, { target: document.body, props: { onclose: () => {} } });
    await vi.waitFor(() => expect(document.querySelector('[role="alert"]')).not.toBeNull());
    expect(document.querySelector('[role="alert"]')?.textContent).toContain('ghost');
  });

  it('says so when there is no panel to open', async () => {
    app.overlayArg = null;
    comp = mount(ExtensionPanel, { target: document.body, props: { onclose: () => {} } });
    await vi.waitFor(() => expect(document.querySelector('.empty')).not.toBeNull());
  });
});
