import { afterEach, describe, expect, it } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import { appendDraft, chatDrafts } from '../../chat/chat-drafts';
import Composer from './Composer.svelte';

let comp: Record<string, unknown> | null = null;

afterEach(() => {
  if (comp) void unmount(comp);
  comp = null;
  document.body.innerHTML = '';
  chatDrafts.delete('l1');
});

describe('Composer drafts', () => {
  it('shows text added to its session while it is open, after what is typed', () => {
    comp = mount(Composer, { target: document.body, props: { lineId: 'l1', agent: 'claude', local: undefined, phone: false } });
    flushSync();
    const box = document.body.querySelector('textarea')!;
    box.value = 'typed';
    box.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();
    appendDraft('l1', 'spoken');
    flushSync();
    expect(box.value).toBe('typed\nspoken');
    appendDraft('l2', 'other');
    flushSync();
    expect(box.value).toBe('typed\nspoken');
    chatDrafts.delete('l2');
  });
});
