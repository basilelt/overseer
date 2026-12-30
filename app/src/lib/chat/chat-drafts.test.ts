import { afterEach, describe, expect, it, vi } from 'vitest';
import { appendDraft, chatDrafts, onDraftAppended } from './chat-drafts';

afterEach(() => chatDrafts.delete('l1'));

describe('appendDraft', () => {
  it('fills the empty box of a session that is not on screen', () => {
    appendDraft('l1', 'hello');
    expect(chatDrafts.get('l1')).toBe('hello');
  });

  it('adds to what is already typed and tells the open box until it closes', () => {
    chatDrafts.set('l1', 'typed\n');
    const seen = vi.fn();
    const off = onDraftAppended('l1', seen);
    appendDraft('l1', 'spoken');
    expect(seen).toHaveBeenCalledWith('typed\nspoken');
    appendDraft('l2', 'elsewhere');
    off();
    appendDraft('l1', 'more');
    expect(seen).toHaveBeenCalledTimes(1);
    expect(chatDrafts.get('l1')).toBe('typed\nspoken\nmore');
    chatDrafts.delete('l2');
  });
});
