import { describe, expect, it } from 'vitest';
import { ReplyQueue } from './replyqueue';

function rig() {
  const sent: string[] = [];
  return { sent, q: new ReplyQueue((d) => void sent.push(d)) };
}

describe('ReplyQueue', () => {
  it('sends straight away when nothing is waiting', () => {
    const { q, sent } = rig();
    q.send('a');
    q.send('b');
    expect(sent).toEqual(['a', 'b']);
  });

  it('holds later replies behind an earlier slot that is still pending', () => {
    const { q, sent } = rig();
    const slot = q.slot();
    q.send('DA1');
    expect(sent).toEqual([]);
    slot('graphics');
    expect(sent).toEqual(['graphics', 'DA1']);
  });

  it('releases in slot order whatever order the slots settle in', () => {
    const { q, sent } = rig();
    const first = q.slot();
    const second = q.slot();
    q.send('tail');
    second('two');
    expect(sent).toEqual([]);
    first('one');
    expect(sent).toEqual(['one', 'two', 'tail']);
  });

  it('a slot settled without a reply releases what waits behind it', () => {
    const { q, sent } = rig();
    const slot = q.slot();
    q.send('DA1');
    slot();
    expect(sent).toEqual(['DA1']);
  });

  it('ignores a slot settled twice', () => {
    const { q, sent } = rig();
    const slot = q.slot();
    slot('x');
    slot('y');
    expect(sent).toEqual(['x']);
  });

  it('keeps sending when the writer throws', () => {
    const sent: string[] = [];
    let fail = true;
    const q = new ReplyQueue((d) => {
      if (fail) {
        fail = false;
        throw new Error('gone');
      }
      sent.push(d);
    });
    q.send('a');
    q.send('b');
    expect(sent).toEqual(['b']);
  });
});
