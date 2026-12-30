import { flushSync, mount, unmount } from 'svelte';
import { afterEach, expect, it, vi } from 'vitest';
import type { ReviewStore } from '../../review/store.svelte';
import type { Thread as ThreadT } from '../../review/types';
import SubmitBar from './SubmitBar.svelte';
import Thread from './Thread.svelte';
import { deferred } from '../../../test/deferred';

let made: ReturnType<typeof mount> | null = null;

afterEach(() => {
  if (made) unmount(made);
  made = null;
  document.body.replaceChildren();
});

const thread = {
  id: 't1', path: 'a.ts', side: 'new', line: 1, code: 'x', status: 'sent', outdated: false, delivery: null, updatedAt: '',
  comments: [{ id: 'c1', author: 'user', body: 'why?', pending: false, at: '2026-01-01T00:00:00Z' }],
} as unknown as ThreadT;

const area = () => document.querySelector('textarea');

function type(text: string) {
  const a = area()!;
  a.value = text;
  a.dispatchEvent(new Event('input', { bubbles: true }));
  flushSync();
}

const settle = async () => {
  await new Promise((r) => queueMicrotask(() => r(null)));
  await Promise.resolve();
  flushSync();
};

function reply() {
  const sent = deferred<boolean>();
  const send = vi.fn(() => sent.promise);
  made = mount(Thread, { target: document.body, props: { thread, store: { reply: send } as unknown as ReviewStore } });
  document.querySelector<HTMLButtonElement>('.replyfake')!.click();
  flushSync();
  type('first');
  const go = () => area()!.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', ctrlKey: true, bubbles: true, cancelable: true }));
  go();
  return { sent, send, go };
}

it('keeps what was typed while a reply was being sent, and sends it once', async () => {
  const { sent, send, go } = reply();
  go();
  expect(send).toHaveBeenCalledTimes(1);
  type('first and more');
  sent.resolve(true);
  await settle();
  expect(area()?.value).toBe('first and more');
});

it('closes the reply box once the reply is sent', async () => {
  const { sent } = reply();
  sent.resolve(true);
  await settle();
  expect(area()).toBeNull();
});

it('keeps a summary changed while the review was being submitted', async () => {
  const sent = deferred<object>();
  const onsubmitted = vi.fn();
  const store = { threads: [], submitting: null, delivery: null, submit: () => sent.promise } as unknown as ReviewStore;
  made = mount(SubmitBar, { target: document.body, props: { store, onsubmitted } });
  document.querySelector<HTMLButtonElement>('.pending')!.click();
  flushSync();
  type('done');
  document.querySelector<HTMLButtonElement>('.btn.primary')!.click();
  type('done, one more thing');
  sent.resolve({ delivery: null, threads: [] });
  await vi.waitFor(() => expect(onsubmitted).toHaveBeenCalled());
  flushSync();
  expect(area()?.value).toBe('done, one more thing');
});
