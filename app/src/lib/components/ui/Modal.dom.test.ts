import { afterEach, describe, expect, it, vi } from 'vitest';
import { createRawSnippet, flushSync, mount, unmount } from 'svelte';
import Modal from './Modal.svelte';

const children = createRawSnippet(() => ({ render: () => '<div><button class="inside">Go</button></div>' }));
const open: Record<string, unknown>[] = [];

function show(closeOnEscape = true) {
  const onclose = vi.fn();
  open.push(mount(Modal, { target: document.body, props: { title: 'T', onclose, closeOnEscape, children } }));
  flushSync();
  return onclose;
}

const press = (key: string, from: Element = document.activeElement ?? document.body) => from.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true }));
const loseFocus = () => {
  document.activeElement?.remove();
  (document.activeElement as HTMLElement | null)?.blur();
  expect(document.activeElement).toBe(document.body);
};

afterEach(() => {
  open.splice(0).forEach((c) => unmount(c));
  document.body.innerHTML = '';
});

describe('Modal closeOnEscape', () => {
  it('closes after the focused control went away', () => {
    const onclose = show();
    loseFocus();
    press('Escape');
    expect(onclose).toHaveBeenCalledOnce();
  });

  it('brings the focus back into the dialog on Tab', () => {
    show();
    loseFocus();
    press('Tab');
    expect(document.activeElement).toBe(document.querySelector('.modal'));
  });

  it('closes only the dialog on top, and nothing underneath hears the key', () => {
    const below = vi.fn();
    window.addEventListener('keydown', below);
    try {
      const first = show();
      const second = show();
      loseFocus();
      press('Escape');
      expect(second).toHaveBeenCalledOnce();
      expect(first).not.toHaveBeenCalled();
      expect(below).not.toHaveBeenCalled();
    } finally {
      window.removeEventListener('keydown', below);
    }
  });

  it('leaves Escape to an open menu', () => {
    const onclose = show();
    loseFocus();
    document.body.insertAdjacentHTML('beforeend', '<div role="menu"></div>');
    press('Escape');
    expect(onclose).not.toHaveBeenCalled();
  });

  it('does nothing for a dialog the app closes itself', () => {
    const onclose = show(false);
    press('Escape');
    loseFocus();
    press('Escape');
    expect(onclose).not.toHaveBeenCalled();
  });
});
