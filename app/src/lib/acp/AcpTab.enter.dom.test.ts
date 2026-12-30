// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import AcpTab from './AcpTab.svelte';
import { acpFeed, resetAcpFeeds } from './acp.svelte';
import { EMPTY_VIEW } from './reduce';
import { ui } from '../mobile/ui.svelte';
import type { AcpSession } from './types';

vi.mock('../state.svelte', () => ({ app: { api: null, client: null, data: { tasks: [] }, conn: { phase: 'open' }, notify: () => {}, notice: () => {} } }));

const tab = { key: 'acp:s1', kind: 'acp', arg: 's1' } as never;
const session: AcpSession = { id: 's1', agent: 'goose', name: 'Goose', cwd: '/w', state: 'ready' };

let comp: Record<string, unknown> | null = null;
const send = vi.fn(async (_: string) => ({ turn: 1 }));

function open(layout: 'phone' | 'desktop') {
  ui.layout = layout;
  const f = acpFeed('s1', () => ({ acpEvents: () => new Promise(() => {}), acpSession: () => new Promise(() => {}) }) as never);
  f.session = session;
  f.view = EMPTY_VIEW;
  f.loaded = true;
  f.synced = true;
  f.send = send;
  comp = mount(AcpTab, { target: document.body, props: { tabKey: 'acp:s1', tab, focused: true } });
  flushSync();
  const box = document.querySelector('textarea') as HTMLTextAreaElement;
  box.value = 'hello';
  box.dispatchEvent(new Event('input', { bubbles: true }));
  flushSync();
  return box;
}

function press(box: HTMLTextAreaElement, init: KeyboardEventInit) {
  const e = new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true, ...init });
  box.dispatchEvent(e);
  flushSync();
  return e;
}

beforeEach(() => send.mockClear());
afterEach(() => {
  if (comp) unmount(comp);
  comp = null;
  document.body.innerHTML = '';
  resetAcpFeeds();
  ui.layout = 'desktop';
});

describe('ACP composer Enter', () => {
  it('keeps Enter as a newline on the phone, like the chat composer', () => {
    const box = open('phone');
    const e = press(box, {});
    expect(send).not.toHaveBeenCalled();
    expect(e.defaultPrevented).toBe(false);
  });

  it('sends on Ctrl+Enter on the phone', () => {
    const box = open('phone');
    const e = press(box, { ctrlKey: true });
    expect(send).toHaveBeenCalledWith('hello');
    expect(e.defaultPrevented).toBe(true);
  });

  it('sends on Enter on desktop and keeps Shift+Enter as a newline', () => {
    const box = open('desktop');
    expect(press(box, { shiftKey: true }).defaultPrevented).toBe(false);
    expect(send).not.toHaveBeenCalled();
    press(box, {});
    expect(send).toHaveBeenCalledWith('hello');
  });
});
