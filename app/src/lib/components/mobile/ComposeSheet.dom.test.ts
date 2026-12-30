import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import ComposeSheet from './ComposeSheet.svelte';

let comp: Record<string, unknown> | null = null;

function open(onclose: () => void) {
  comp = mount(ComposeSheet, { target: document.body, props: { targetKey: 'term:t1', onclose } });
  flushSync();
  return document.body.querySelector('textarea')!;
}

function shut() {
  if (comp) unmount(comp);
  comp = null;
}

afterEach(() => {
  shut();
  document.body.innerHTML = '';
});

describe('ComposeSheet', () => {
  it('closes on Escape and keeps the draft', () => {
    const onclose = vi.fn();
    const box = open(onclose);
    box.value = 'half a thought';
    box.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();
    box.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, isComposing: true }));
    expect(onclose).not.toHaveBeenCalled();
    box.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    expect(onclose).toHaveBeenCalledOnce();
    shut();
    expect(open(onclose).value).toBe('half a thought');
  });

  it('closes on Escape from its buttons too', () => {
    const onclose = vi.fn();
    open(onclose);
    document.body.querySelector<HTMLElement>('header button')!.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    expect(onclose).toHaveBeenCalledOnce();
  });
});
