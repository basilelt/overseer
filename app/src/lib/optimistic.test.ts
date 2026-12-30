import { describe, expect, it } from 'vitest';
import { Optimistic } from './optimistic';

type Row = { id: string; name: string; pinned?: boolean; state: string };
const row = (over: Partial<Row> = {}): Row => ({ id: 'a', name: 'saved', state: 'idle', ...over });

describe('Optimistic', () => {
  it('puts back only the changed fields and keeps what arrived meanwhile', () => {
    const e = new Optimistic<Row>().begin(row(), { name: 'new', pinned: true });
    expect(e.undo(row({ name: 'new', pinned: true, state: 'busy' }))).toEqual({ id: 'a', name: 'saved', pinned: undefined, state: 'busy' });
  });

  it('keeps a field that somebody else changed meanwhile', () => {
    const e = new Optimistic<Row>().begin(row(), { name: 'mine' });
    expect(e.undo(row({ name: 'theirs' })).name).toBe('theirs');
  });

  it.each([
    ['first', 'second'],
    ['second', 'first'],
  ])('ends on the saved value when two edits of a field fail, the %s then the %s', (one) => {
    const all = new Optimistic<Row>();
    const first = all.begin(row(), { name: 'one' });
    const second = all.begin(row({ name: 'one' }), { name: 'two' });
    let now = row({ name: 'two' });
    for (const e of one === 'first' ? [first, second] : [second, first]) {
      now = e.undo(now);
      e.end();
    }
    expect(now.name).toBe('saved');
  });

  it('goes back to what was saved between two edits', () => {
    const all = new Optimistic<Row>();
    all.begin(row(), { name: 'one' });
    const second = all.begin(row({ name: 'accepted' }), { name: 'two' });
    expect(second.undo(row({ name: 'two' })).name).toBe('accepted');
  });

  it('goes back to an accepted edit when the later ones of the field are refused', () => {
    const all = new Optimistic<Row>();
    const edits = [true, false, true].map((pinned, i) => all.begin(row({ pinned: [false, true, false][i] }), { pinned }));
    edits[0].accept(row({ pinned: true }));
    let now = row({ pinned: true });
    for (const e of edits.slice(1)) now = e.undo(now);
    expect(now.pinned).toBe(true);
  });

  it('starts afresh once every edit of a row has ended', () => {
    const all = new Optimistic<Row>();
    all.begin(row(), { name: 'one' }).end();
    const next = all.begin(row({ name: 'one' }), { name: 'two' });
    expect(next.undo(row({ name: 'two' })).name).toBe('one');
  });
});
