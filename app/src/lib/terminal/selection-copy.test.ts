import { describe, expect, it, vi } from 'vitest';
import { SelectionManager } from 'ghostty-web';
import { eventTarget } from '../../test/fake-events';
import { finishSelectionOnInterruption, releaseOutside, routeCopies } from './selection-copy';

function fakeManager() {
  const native = vi.fn();
  return { native, sm: { copyToClipboard: native as (text: string) => void } };
}

describe('routeCopies', () => {
  it('sends the copied selection to the app clipboard instead of navigator.clipboard', () => {
    const { native, sm } = fakeManager();
    const copy = vi.fn(async () => {});
    routeCopies(sm, copy);
    sm.copyToClipboard('hello');
    expect(copy).toHaveBeenCalledWith('hello');
    expect(native).not.toHaveBeenCalled();
  });

  it('copies image cells as blanks', () => {
    const { sm } = fakeManager();
    const copy = vi.fn(async () => {});
    routeCopies(sm, copy);
    const m = String.fromCodePoint(0x10fffc);
    sm.copyToClipboard(`a  \n${m}${m}\nb`);
    expect(copy).toHaveBeenCalledWith('a  \n  \nb');
  });

  it('ignores an empty selection', () => {
    const { sm } = fakeManager();
    const copy = vi.fn(async () => {});
    routeCopies(sm, copy);
    sm.copyToClipboard('');
    expect(copy).not.toHaveBeenCalled();
  });

  it('swallows a rejected copy', async () => {
    const { sm } = fakeManager();
    const copy = vi.fn(() => Promise.reject(new Error('denied')));
    routeCopies(sm, copy);
    sm.copyToClipboard('x');
    await Promise.resolve();
    expect(copy).toHaveBeenCalledOnce();
  });

  it('leaves a terminal without a selection manager alone', () => {
    expect(() => routeCopies(undefined, async () => {})).not.toThrow();
    expect(() => routeCopies({}, async () => {})).not.toThrow();
  });

  it('catches the copy of the real ghostty-web selection manager, used by Cmd+C and mouse selection', () => {
    const sm = Object.create(SelectionManager.prototype) as { copySelection(): boolean };
    Object.assign(sm, { hasSelection: () => true, getSelection: () => 'from ghostty' });
    const copy = vi.fn(async () => {});
    routeCopies(sm as never, copy);
    expect(sm.copySelection()).toBe(true);
    expect(copy).toHaveBeenCalledWith('from ghostty');
  });
});

describe('finishSelectionOnInterruption', () => {
  it('finishes terminal selection when blur or pointer cancellation skips mouseup', () => {
    const win = new EventTarget();
    const terminal = new EventTarget();
    const doc = new EventTarget();
    const received: string[] = [];
    doc.addEventListener('mouseup', () => received.push('mouseup'));
    const stop = finishSelectionOnInterruption(win, terminal, doc);

    win.dispatchEvent(new Event('blur'));
    terminal.dispatchEvent(new Event('pointercancel'));

    expect(received).toEqual(['mouseup', 'mouseup']);
    stop();
    win.dispatchEvent(new Event('blur'));
    expect(received).toHaveLength(2);
  });
});

describe('releaseOutside', () => {
  function setup() {
    const win = eventTarget();
    const inside = {};
    const terminal = { ...eventTarget(), contains: (n: unknown) => n === inside, getBoundingClientRect: () => ({ left: 10, top: 20, right: 110, bottom: 220 }) };
    const released: [number, number, number][] = [];
    const stop = releaseOutside(win, terminal as never, (...args) => void released.push(args));
    const press = (button = 0) => terminal.fire('mousedown', { button, clientX: 50, clientY: 60, target: inside });
    return { win, terminal, inside, released, stop, press };
  }

  it('releases at the nearest cell when the button comes up outside the terminal', () => {
    const { win, released, press } = setup();
    press();
    win.fire('pointerup', { button: 0, clientX: 300, clientY: 5, target: {} });
    expect(released).toEqual([[0, 109, 20]]);
    win.fire('pointerup', { button: 0, clientX: 300, clientY: 5, target: {} });
    expect(released).toHaveLength(1);
  });

  it('releases the right button when the menu it opened takes the release, which sends no mouseup', () => {
    const { win, released, press } = setup();
    press(2);
    win.fire('pointerup', { button: 2, clientX: 56, clientY: 66, target: {} });
    expect(released).toEqual([[2, 56, 66]]);
  });

  it('leaves a release inside the terminal to ghostty-web', () => {
    const { win, terminal, inside, released, press } = setup();
    press();
    win.fire('pointerup', { button: 0, clientX: 50, clientY: 60, target: inside });
    terminal.fire('mouseup', { button: 0, clientX: 50, clientY: 60, target: inside });
    win.fire('blur');
    win.fire('pointerup', { button: 0, clientX: 300, clientY: 5, target: {} });
    expect(released).toEqual([]);
  });

  it('sends nothing for a click that never touched the terminal', () => {
    const { win, released } = setup();
    win.fire('pointerup', { button: 0, clientX: 300, clientY: 5, target: {} });
    win.fire('blur');
    win.fire('pointercancel');
    expect(released).toEqual([]);
  });

  it('releases where the press was when blur or pointer cancellation skips the release', () => {
    const { win, released, press } = setup();
    press();
    win.fire('blur');
    press(2);
    win.fire('pointercancel');
    win.fire('pointercancel');
    expect(released).toEqual([[0, 50, 60], [2, 50, 60]]);
  });

  it('detaches every listener on stop', () => {
    const { win, terminal, stop } = setup();
    expect(win.count() + terminal.count()).toBeGreaterThan(0);
    stop();
    expect(win.count() + terminal.count()).toBe(0);
  });
});
