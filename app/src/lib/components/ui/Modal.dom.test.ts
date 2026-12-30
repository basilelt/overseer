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

  it('closes when something behind it took the focus, which does not hear the key', () => {
    document.body.insertAdjacentHTML('beforeend', '<textarea></textarea>');
    const behind = document.querySelector('textarea')!;
    const heard = vi.fn();
    behind.addEventListener('keydown', heard);
    const onclose = show();
    behind.focus();
    press('a');
    expect(heard).toHaveBeenCalledOnce();
    press('Escape');
    expect(onclose).toHaveBeenCalledOnce();
    expect(heard).toHaveBeenCalledOnce();
  });

  it('leaves Escape to another popup that has the focus', () => {
    const onclose = show();
    document.body.insertAdjacentHTML('beforeend', '<div role="dialog"><input></div>');
    document.querySelector<HTMLElement>('[role="dialog"] > input')!.focus();
    press('Escape');
    expect(onclose).not.toHaveBeenCalled();
  });

  it.each([{ isComposing: true }, { keyCode: 229 }])('stays open for the Escape that ends a composition (%o)', (how) => {
    const onclose = show();
    const e = new KeyboardEvent('keydown', { key: 'Escape', bubbles: true });
    for (const [k, v] of Object.entries(how)) Object.defineProperty(e, k, { value: v });
    document.querySelector('.inside')!.dispatchEvent(e);
    expect(onclose).not.toHaveBeenCalled();
  });

  it('keeps a dialog open while one above it or a menu is, even with the focus inside it', () => {
    const onclose = show();
    const inside = document.querySelector<HTMLElement>('.inside')!;
    show();
    inside.focus();
    press('Escape');
    expect(onclose).not.toHaveBeenCalled();
    unmount(open.pop()!);
    document.body.insertAdjacentHTML('beforeend', '<div role="menu"></div>');
    press('Escape', inside);
    expect(onclose).not.toHaveBeenCalled();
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

describe('Modal closed by a click outside', () => {
  const click = (on: Element) => {
    const down = new MouseEvent('mousedown', { bubbles: true, cancelable: true });
    on.dispatchEvent(down);
    return down.defaultPrevented;
  };

  it('closes without the click taking the focus away from what gets it back', () => {
    const onclose = show();
    expect(click(document.querySelector('.backdrop')!)).toBe(true);
    expect(onclose).toHaveBeenCalledOnce();
  });

  it('leaves the clicks inside alone', () => {
    const onclose = show();
    expect(click(document.querySelector('.inside')!)).toBe(false);
    expect(onclose).not.toHaveBeenCalled();
  });
});

describe('Modal and the focus', () => {
  const field = createRawSnippet(() => ({ render: () => '<div><input class="field"></div>', setup: (el) => el.querySelector('input')!.focus() }));
  const terminal = () => {
    const el = document.body.appendChild(document.createElement('textarea'));
    el.focus();
    return el;
  };
  const dialog = (content: typeof children, onclose: () => void = () => {}) => {
    const c = mount(Modal, { target: document.body, props: { title: 'T', onclose, closeOnEscape: true, children: content } });
    open.push(c);
    flushSync();
    return () => {
      open.splice(open.indexOf(c), 1);
      unmount(c);
      flushSync();
    };
  };

  it('gives the focus back when one of its fields took it by itself', () => {
    const el = terminal();
    const close = dialog(field);
    expect(document.activeElement).toBe(document.querySelector('.field'));
    close();
    expect(document.activeElement).toBe(el);
  });

  it('gives it back to what had it before the dialog it replaced', () => {
    const el = terminal();
    const closeFirst = dialog(field);
    const closeSecond = dialog(field);
    closeFirst();
    closeSecond();
    expect(document.activeElement).toBe(el);
  });

  it('leaves it alone when something outside took it meanwhile', () => {
    terminal();
    const close = dialog(field);
    const other = terminal();
    close();
    expect(document.activeElement).toBe(other);
  });

  it.each(['Escape', 'a click outside'])('sends the edit in progress before it closes on %s', (how) => {
    const seen: string[] = [];
    dialog(field, () => seen.push('close'));
    document.querySelector('.field')!.addEventListener('blur', () => seen.push('blur'));
    if (how === 'Escape') press('Escape');
    else document.querySelector('.backdrop')!.dispatchEvent(new MouseEvent('mousedown', { bubbles: true, cancelable: true }));
    expect(seen).toEqual(['blur', 'close']);
  });
});
