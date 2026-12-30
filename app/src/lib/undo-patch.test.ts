import { describe, expect, it } from 'vitest';
import { undoPatch } from './undo-patch';

type Row = { name: string; pinned?: boolean; state: string };

describe('undoPatch', () => {
  it('puts back only the changed fields and keeps what arrived meanwhile', () => {
    const prev: Row = { name: 'old', state: 'idle' };
    expect(undoPatch({ name: 'new', pinned: true, state: 'busy' }, prev, { name: 'new', pinned: true })).toEqual({ name: 'old', pinned: undefined, state: 'busy' });
  });

  it('keeps a field that somebody else changed meanwhile', () => {
    const prev: Row = { name: 'old', state: 'idle' };
    expect(undoPatch({ name: 'theirs', state: 'idle' }, prev, { name: 'mine' })).toEqual({ name: 'theirs', state: 'idle' });
  });
});
