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

  it('removes an extension only after the confirmation click', async () => {
    button('Remove')!.click();
    flushSync();
    expect(document.body.textContent).toContain('Hello');
    (document.querySelector('.btn.danger') as HTMLButtonElement).click();
    await vi.waitFor(() => expect(document.querySelector('li .head')).toBeNull());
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
