// @vitest-environment happy-dom
import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import ExtNode from './ExtNode.svelte';
import { openExternal } from '../../ports/ports.svelte';

vi.mock('../../ports/ports.svelte', () => ({ openExternal: vi.fn() }));

describe('a link of an extension panel', () => {
  let comp: Record<string, unknown> | null = null;
  const url = 'https://example.com@other.test/a?b=1';

  const draw = (net: boolean, to = url) => {
    comp = mount(ExtNode, { target: document.body, props: { node: { type: 'stack', children: [{ type: 'link', label: 'Docs', url: to }] }, inputs: {}, act: () => {}, busy: false, net } });
    flushSync();
  };
  const click = (label: string) => {
    [...document.querySelectorAll<HTMLElement>('a, button')].find((b) => b.textContent?.trim() === label)!.click();
    flushSync();
  };

  afterEach(() => {
    if (comp) unmount(comp);
    comp = null;
    vi.mocked(openExternal).mockClear();
    document.body.innerHTML = '';
  });

  it('shows the site it leads to, not what the address pretends', () => {
    draw(true);
    expect(document.querySelector('.link small')?.textContent).toBe('other.test');
  });

  it('opens at once when the extension may use the network', () => {
    draw(true);
    click('Docs');
    expect(openExternal).toHaveBeenCalledExactlyOnceWith(url);
  });

  it('shows the full address and opens only after Open when it may not', () => {
    draw(false);
    expect(document.querySelector('a')).toBeNull();
    click('Docs');
    expect(openExternal).not.toHaveBeenCalled();
    expect(document.querySelector('.address')?.textContent).toBe(url);
    click('Cancel');
    expect(document.querySelector('.address')).toBeNull();
    expect(openExternal).not.toHaveBeenCalled();
    click('Docs');
    click('Open');
    expect(openExternal).toHaveBeenCalledExactlyOnceWith(url);
    expect(document.querySelector('.address')).toBeNull();
  });

  it('draws nothing for an address that cannot be read', () => {
    draw(false, 'https://');
    expect(document.querySelector('.link')).toBeNull();
  });
});
