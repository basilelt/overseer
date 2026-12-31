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

it.each([
  ['done', null, 1, ''],
  ['done, one more thing', null, 0, 'done, one more thing'],
  ['done', { body: 'a line comment' }, 0, ''],
])('stays open for what was typed while the review was being submitted (%s, %j)', async (after, draft, closes, left) => {
  const sent = deferred<object>();
  const onsubmitted = vi.fn();
  const store = { threads: [], submitting: null, delivery: null, draft, submit: () => sent.promise } as unknown as ReviewStore;
  made = mount(SubmitBar, { target: document.body, props: { store, onsubmitted } });
  document.querySelector<HTMLButtonElement>('.pending')!.click();
  flushSync();
  type('done');
  document.querySelector<HTMLButtonElement>('.btn.primary')!.click();
  type(after);
  sent.resolve({ delivery: null, threads: [] });
  for (let i = 0; i < 10; i++) await settle();
  expect(onsubmitted).toHaveBeenCalledTimes(closes);
  expect(area()?.value ?? '').toBe(left);
});

it('sends an edit once and keeps what was typed meanwhile', async () => {
  const sent = deferred<boolean>();
  const edit = vi.fn(() => sent.promise);
  const waiting = { ...thread, comments: [{ ...thread.comments[0], pending: true }] };
  made = mount(Thread, { target: document.body, props: { thread: waiting, store: { edit } as unknown as ReviewStore } });
  document.querySelector<HTMLButtonElement>('.icon-btn')!.click();
  flushSync();
  type('why not?');
  const go = () => area()!.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', ctrlKey: true, bubbles: true, cancelable: true }));
  go();
  go();
  expect(edit).toHaveBeenCalledTimes(1);
  type('why not? really');
  sent.resolve(true);
  await settle();
  expect(area()?.value).toBe('why not? really');
});
