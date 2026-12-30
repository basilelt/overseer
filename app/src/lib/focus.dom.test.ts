import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import { dialogFocus } from './focus';
import { settings } from './settings/settings.svelte';
import { app } from './state.svelte';
import HostChip from './components/titlebar/HostChip.svelte';

function add<K extends keyof HTMLElementTagNameMap>(tag: K, to: Element = document.body, focus = true) {
  const el = to.appendChild(document.createElement(tag));
  if (focus) el.focus();
  return el;
}

function dialog() {
  const held = dialogFocus();
  const el = add('div', document.body, false);
  el.setAttribute('role', 'dialog');
  el.setAttribute('aria-modal', 'true');
  el.tabIndex = -1;
  return { el, mounted: () => held(el) };
}

const touch = () => vi.stubGlobal('matchMedia', () => ({ matches: true, addEventListener() {}, removeEventListener() {} }));

afterEach(() => {
  document.body.innerHTML = '';
  vi.unstubAllGlobals();
  app.open(null);
});

describe('dialogFocus', () => {
  it('finds its way back through a dialog whose content went away before it was replaced', () => {
    const card = add('button');
    const details = dialog();
    const edit = add('button', details.el);
    const leaveDetails = details.mounted();
    edit.remove();
    document.body.focus();
    const palette = dialog();
    const leavePalette = palette.mounted();
    details.el.remove();
    add('input', palette.el);
    leaveDetails();
    palette.el.remove();
    leavePalette();
    expect(document.activeElement).toBe(card);
  });

  it('goes to the dialog underneath when the control that had the focus is gone', () => {
    const below = dialog();
    const inside = add('button', below.el);
    below.mounted();
    const top = dialog();
    const leave = top.mounted();
    inside.remove();
    top.el.remove();
    leave();
    expect(document.activeElement).toBe(below.el);
  });

  it('goes to the task card drawn again since', () => {
    const card = add('div', document.body, false);
    card.dataset.task = 't1';
    add('button', card);
    const d = dialog();
    const leave = d.mounted();
    card.remove();
    const again = add('div', document.body, false);
    again.dataset.task = 't1';
    again.tabIndex = 0;
    d.el.remove();
    leave();
    expect(document.activeElement).toBe(again);
  });

  it.each([
    ['a dialog that took the focus by itself does not raise the keyboard', true, false],
    ['a dialog that did not gives the focus back', false, true],
  ])('on a touch screen, %s', (_, takes, back) => {
    touch();
    const terminal = add('textarea');
    const d = dialog();
    if (takes) add('textarea', d.el);
    const leave = d.mounted();
    if (!takes) add('button', d.el);
    d.el.remove();
    leave();
    expect(document.activeElement === terminal).toBe(back);
  });
});

describe('the overlay', () => {
  it('sends the edit in progress before another one replaces it', () => {
    app.open('settings');
    const d = dialog();
    const seen: string[] = [];
    add('input', d.el).addEventListener('blur', () => seen.push(String(app.overlay)));
    app.open('palette');
    expect(seen).toEqual(['settings']);
  });
});

describe('the host menu', () => {
  it('gives the focus to its button before the dialog it opens', async () => {
    const chip = mount(HostChip, { target: document.body });
    try {
      document.querySelector<HTMLElement>('.chip')!.click();
      await vi.waitFor(() => expect(document.querySelector('[role="menuitem"]')).not.toBeNull());
      const connect = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].at(-1)!;
      connect.focus();
      connect.click();
      flushSync();
      expect(app.overlay).toBe('connect');
      expect(document.activeElement).toBe(document.querySelector('.chip'));
    } finally {
      unmount(chip);
    }
  });

  it('leaves the focus to the session of the host picked in it', async () => {
    vi.spyOn(app, 'connect').mockImplementation(() => undefined as never);
    settings.recentHosts = [{ kind: 'ssh', host: 'a', label: 'a' }];
    const chip = mount(HostChip, { target: document.body });
    try {
      document.querySelector<HTMLElement>('.chip')!.click();
      await vi.waitFor(() => expect(document.querySelector('[role="menuitem"]')).not.toBeNull());
      const host = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((b) => b.textContent === 'a')!;
      host.focus();
      host.click();
      flushSync();
      expect(document.querySelector('[role="menu"]')).toBeNull();
      expect(document.activeElement === document.querySelector('.chip')).toBe(app.overlay === 'connect');
      expect(app.overlay).toBeNull();
    } finally {
      unmount(chip);
      settings.recentHosts = [];
      vi.restoreAllMocks();
    }
  });
});
