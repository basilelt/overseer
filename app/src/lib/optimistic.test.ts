import { describe, expect, it, vi } from 'vitest';
import { Optimistic } from './optimistic';

type Row = { id: string; name: string; pinned?: boolean; state?: string; updatedAt?: string };

function rig(first: Row = { id: 'a', name: 'saved', pinned: false }) {
  let rows: Row[] = [first, { id: 'b', name: 'other' }];
  const put = vi.fn((next: Row[]) => void (rows = next));
  const edits = new Optimistic<Row>(() => rows, put);
  const change = (patch: Partial<Row>) => {
    let accept!: (r: Row) => void;
    let refuse!: () => void;
    const done = edits
      .save('a', patch, () => new Promise<Row>((ok, no) => ((accept = ok), (refuse = () => no(new Error('refused'))))))
      .then(() => true, () => false);
    return { accept: (r: Row) => (accept(r), done), refuse: () => (refuse(), done) };
  };
  const event = (next: Row[]) => (rows = edits.over(next));
  return { edits, put, change, event, row: () => rows.find((r) => r.id === 'a'), rows: () => rows };
}

const row = (over: Partial<Row> = {}): Row => ({ id: 'a', name: 'saved', pinned: false, ...over });

describe('Optimistic', () => {
  it('shows an edit at once and the row of the daemon after it answered', async () => {
    const r = rig();
    const e = r.change({ name: 'new' });
    expect(r.row()).toEqual(row({ name: 'new' }));
    await e.accept(row({ name: 'New', state: 'x' }));
    expect(r.row()).toEqual(row({ name: 'New', state: 'x' }));
  });

  it('puts back a refused edit and keeps what an event changed meanwhile', async () => {
    const r = rig();
    const e = r.change({ name: 'new' });
    r.event([row({ state: 'busy' }), { id: 'c', name: 'added' }]);
    expect(r.row()).toEqual(row({ name: 'new', state: 'busy' }));
    await e.refuse();
    expect(r.rows()).toEqual([row({ state: 'busy' }), { id: 'c', name: 'added' }]);
  });

  it('keeps a value somebody else saved, the same as the refused one included', async () => {
    const r = rig();
    const e = r.change({ name: 'one' });
    r.event([row({ name: 'one', state: 'theirs' })]);
    await e.refuse();
    expect(r.row()).toEqual(row({ name: 'one', state: 'theirs' }));
  });

  it.each([['in order', [0, 1]], ['the other way round', [1, 0]]])('ends on the saved value when two edits of a field are refused %s', async (_, order) => {
    const r = rig();
    const edits = [r.change({ name: 'one' }), r.change({ name: 'two' })];
    for (const i of order as number[]) await edits[i].refuse();
    expect(r.row()).toEqual(row());
  });

  it('goes back to an accepted edit when the later ones of the field are refused', async () => {
    const r = rig();
    const [on, off, again] = [true, false, true].map((pinned) => r.change({ pinned }));
    await on.accept(row({ pinned: true }));
    expect(r.row()!.pinned).toBe(true);
    await off.refuse();
    await again.refuse();
    expect(r.row()!.pinned).toBe(true);
  });

  it('keeps showing an edit while the answer to another one arrives', async () => {
    const r = rig();
    const name = r.change({ name: 'new' });
    const pin = r.change({ pinned: true });
    await name.accept(row({ name: 'new' }));
    expect(r.row()).toEqual(row({ name: 'new', pinned: true }));
    await pin.accept(row({ name: 'new', pinned: true }));
    expect(r.row()).toEqual(row({ name: 'new', pinned: true }));
  });

  it('keeps the newest accepted value when the answers arrive swapped', async () => {
    const r = rig();
    const [one, two, three] = ['one', 'two', 'three'].map((name) => r.change({ name }));
    await two.accept(row({ name: 'two' }));
    await one.accept(row({ name: 'one' }));
    await three.refuse();
    expect(r.row()!.name).toBe('two');
  });

  it('keeps what a slow edit did when a later one was answered first', async () => {
    const r = rig();
    const start = r.change({ state: 'started' });
    const name = r.change({ name: 'new' });
    await name.accept(row({ name: 'new' }));
    await start.accept({ ...row({ state: 'started', name: 'old answer' }), pinned: true });
    expect(r.row()).toEqual(row({ state: 'started', name: 'new', pinned: true }));
  });

  it('ignores an answer older than what an event brought meanwhile', async () => {
    const r = rig();
    const e = r.change({ name: 'mine' });
    r.event([row({ name: 'theirs', updatedAt: '2026-01-01T00:00:02Z' })]);
    await e.accept(row({ name: 'mine', updatedAt: '2026-01-01T00:00:01Z' }));
    expect(r.row()!.name).toBe('theirs');
  });

  it('tells what the daemon last said about a row with open edits', () => {
    const r = rig();
    r.change({ name: 'new' });
    expect(r.edits.said(r.row()!)).toEqual(row());
    expect(r.edits.said({ id: 'z', name: 'z' })).toEqual({ id: 'z', name: 'z' });
  });

  it('keeps a step the daemon did when a later step of the same edit fails', async () => {
    const r = rig();
    await expect(
      r.edits.save('a', { state: 'started', name: 'new' }, async (accept) => {
        accept(row({ state: 'started' }));
        throw new Error('refused');
      }),
    ).rejects.toThrow('refused');
    expect(r.row()).toEqual(row({ state: 'started' }));
  });

  it('does not bring back a row deleted meanwhile, and still sends an edit of a row it does not know', async () => {
    const r = rig();
    const e = r.change({ name: 'new' });
    r.event([]);
    await e.accept(row({ name: 'new' }));
    expect(r.rows()).toEqual([]);
    const send = vi.fn(async () => row());
    await r.edits.save('a', { name: 'x' }, send);
    expect(send).toHaveBeenCalledOnce();
    expect(r.rows()).toEqual([]);
  });

  it('hands rows through untouched while nothing is open', async () => {
    const r = rig();
    await r.change({ name: 'new' }).refuse();
    const rows = [row()];
    expect(r.edits.over(rows)).toBe(rows);
  });
});
