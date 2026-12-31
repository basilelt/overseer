import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import Entry from './Entry.svelte';

const copied = vi.fn();
vi.mock('../../chat/copy-flash', () => ({ copyFlash: (text: string) => copied(text) }));

let comp: Record<string, unknown> | null = null;
const q = (sel: string) => document.body.querySelector<HTMLElement>(sel);

afterEach(() => {
  if (comp) unmount(comp);
  comp = null;
  document.body.innerHTML = '';
  copied.mockReset();
});

describe('a message with a long paste', () => {
  const log = Array.from({ length: 40 }, (_, i) => `row ${i}`).join('\n');
  const show = (truncated = false) => {
    comp = mount(Entry, { target: document.body, props: { entry: { id: 'u1', seq: 1, rev: 1, at: null, kind: 'user', text: '[Pasted text #1 +40 lines]\nwhy?', pastes: [{ at: 0, lines: 40, text: log, truncated }] } } });
  };

  it('is folded to its first line and opens on a click', () => {
    show();
    expect(q('.utext')!.textContent).toMatch(/row 0\s*40 pasted lines\s*why\?/);
    expect(q('pre')).toBeNull();
    q('.paste')!.click();
    flushSync();
    expect(q('pre')!.textContent).toBe(log);
    expect(q('.paste')!.getAttribute('aria-expanded')).toBe('true');
    q('.paste')!.click();
    flushSync();
    expect(q('pre')).toBeNull();
  });

  it('says when the paste was cut', () => {
    show(true);
    q('.paste')!.click();
    flushSync();
    expect(q('pre')!.textContent).toMatch(/row 39\n\S/);
  });

  it('is copied whole', () => {
    show();
    q('.copy')!.click();
    expect(copied).toHaveBeenCalledWith(`${log}\nwhy?`);
  });
});
