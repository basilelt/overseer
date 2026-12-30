import { flushSync, mount, unmount } from 'svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import Body from './Body.svelte';

let made: ReturnType<typeof mount> | null = null;

afterEach(() => {
  if (made) unmount(made);
  made = null;
  document.body.innerHTML = '';
});

describe('review comment body', () => {
  it('applies the suggestion whose button was clicked', () => {
    const onapply = vi.fn();
    made = mount(Body, { target: document.body, props: { body: '```suggestion\none\n```\nor\n```suggestion\ntwo\n```', code: 'zero', onapply } });
    const buttons = document.querySelectorAll('button');
    expect(buttons).toHaveLength(2);
    buttons[0].click();
    flushSync();
    expect(onapply.mock.calls).toEqual([[['one']]]);
  });

  it('offers no button without a handler', () => {
    made = mount(Body, { target: document.body, props: { body: '```suggestion\none\n```', code: 'zero' } });
    expect(document.querySelectorAll('button')).toHaveLength(0);
  });
});
