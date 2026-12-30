import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import CommandPalette from './CommandPalette.svelte';
import TitleBar from '../TitleBar.svelte';

let terminal: HTMLTextAreaElement;
const open: Record<string, unknown>[] = [];

function show(component: typeof CommandPalette | typeof TitleBar) {
  const c = mount(component as typeof CommandPalette, { target: document.body, props: { onclose: () => {} } });
  open.push(c);
  flushSync();
  return () => {
    open.splice(open.indexOf(c), 1);
    unmount(c);
    flushSync();
  };
}

beforeEach(() => {
  terminal = document.body.appendChild(document.createElement('textarea'));
  terminal.focus();
});

afterEach(() => {
  open.splice(0).forEach((c) => unmount(c));
  document.body.innerHTML = '';
});

describe('command palette focus', () => {
  it('gives the focus back to the terminal when it closes', () => {
    const close = show(CommandPalette);
    expect(document.activeElement?.getAttribute('role')).toBe('combobox');
    close();
    expect(document.activeElement).toBe(terminal);
  });

  it('leaves the focus where the command it ran put it', () => {
    const close = show(CommandPalette);
    const url = document.body.appendChild(document.createElement('input'));
    url.focus();
    close();
    expect(document.activeElement).toBe(url);
  });

  it('closes on a click outside without the click taking the focus away', () => {
    show(CommandPalette);
    const down = new MouseEvent('mousedown', { bubbles: true, cancelable: true });
    document.querySelector('.backdrop')!.dispatchEvent(down);
    expect(down.defaultPrevented).toBe(true);
  });

  it('is opened by the title bar without taking the focus from the terminal first', () => {
    show(TitleBar);
    const down = new MouseEvent('mousedown', { bubbles: true, cancelable: true });
    document.querySelector('[data-tour="palette"]')!.dispatchEvent(down);
    expect(down.defaultPrevented).toBe(true);
  });
});
