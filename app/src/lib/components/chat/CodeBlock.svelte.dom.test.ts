// @vitest-environment happy-dom
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import Markdown from './Markdown.svelte';

const h = vi.hoisted(() => {
  const done = new Map<string, string>();
  return {
    cached: (code: string) => done.get(code) ?? null,
    highlight: vi.fn(async (code: string) => {
      done.set(code, `<b>${code.length}</b>`);
      return done.get(code)!;
    }),
  };
});
vi.mock('../../review/highlight', async (real) => ({ ...(await real<object>()), cachedHighlight: h.cached, highlightCode: h.highlight }));
vi.mock('../../review/window', async (real) => ({
  ...(await real<object>()),
  watchNear: (_el: Element, cb: (near: boolean) => void) => {
    cb(true);
    return () => {};
  },
}));

let comp: Record<string, unknown> | null = null;
beforeEach(() => vi.useFakeTimers());
afterEach(() => {
  if (comp) void unmount(comp);
  comp = null;
  document.body.innerHTML = '';
  h.highlight.mockClear();
  vi.useRealTimers();
});

it('colours a block at once, then waits until it stops growing', async () => {
  const props = $state({ text: '```ts\nconst a = 1;' });
  comp = mount(Markdown, { target: document.body, props });
  flushSync();
  expect(h.highlight).toHaveBeenCalledTimes(1);
  for (let i = 0; i < 50; i++) {
    props.text += `\nconst b${i} = 1;`;
    flushSync();
    await vi.advanceTimersByTimeAsync(80);
  }
  expect(h.highlight).toHaveBeenCalledTimes(1);
  await vi.advanceTimersByTimeAsync(400);
  expect(h.highlight).toHaveBeenCalledTimes(2);
  flushSync();
  expect(document.querySelector('b')).not.toBeNull();
});
