import { describe, expect, it, vi } from 'vitest';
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

describe('ReplyQueue watchdog', () => {
  it('drops a slot that never settles and releases what waits behind it', () => {
    vi.useFakeTimers();
    try {
      const sent: string[] = [];
      const q = new ReplyQueue((d) => void sent.push(d), 1000);
      const stuck = q.slot();
      q.send('typed');
      vi.advanceTimersByTime(999);
      expect(sent).toEqual([]);
      vi.advanceTimersByTime(1);
      expect(sent).toEqual(['typed']);
      stuck('late');
      expect(sent).toEqual(['typed']);
    } finally {
      vi.useRealTimers();
    }
  });

  it('gives each slot its own timeout once it reaches the head', () => {
    vi.useFakeTimers();
    try {
      const sent: string[] = [];
      const q = new ReplyQueue((d) => void sent.push(d), 3000);
      const a = q.slot();
      const b = q.slot();
      vi.advanceTimersByTime(2500);
      a('A');
      vi.advanceTimersByTime(1000);
      b('B');
      expect(sent).toEqual(['A', 'B']);
    } finally {
      vi.useRealTimers();
    }
  });

  it('runs one timer however many slots are open, and none once settled or disposed', () => {
    vi.useFakeTimers();
    try {
      const q = new ReplyQueue(() => {});
      const slots = Array.from({ length: 20 }, () => q.slot());
      expect(vi.getTimerCount()).toBe(1);
      slots.forEach((s) => s('x'));
      expect(vi.getTimerCount()).toBe(0);
      q.slot();
      expect(vi.getTimerCount()).toBe(1);
      q.dispose();
      expect(vi.getTimerCount()).toBe(0);
    } finally {
      vi.useRealTimers();
    }
  });

  it('holds what is typed for one timeout however many slots are stuck', () => {
    vi.useFakeTimers();
    try {
      const sent: string[] = [];
      const q = new ReplyQueue((d) => void sent.push(d), 1000);
      for (let i = 0; i < 5; i++) q.slot();
      q.send('typed');
      vi.advanceTimersByTime(999);
      expect(sent).toEqual([]);
      vi.advanceTimersByTime(1);
      expect(sent).toEqual(['typed']);
    } finally {
      vi.useRealTimers();
    }
  });

  it('waits for a slot opened behind a stuck one only until its own timeout', () => {
    vi.useFakeTimers();
    try {
      const sent: string[] = [];
      const q = new ReplyQueue((d) => void sent.push(d), 1000);
      q.slot();
      vi.advanceTimersByTime(500);
      q.slot();
      q.send('typed');
      vi.advanceTimersByTime(999);
      expect(sent).toEqual([]);
      vi.advanceTimersByTime(1);
      expect(sent).toEqual(['typed']);
    } finally {
      vi.useRealTimers();
    }
  });

  it('releases what is typed on time when the clock is set back', () => {
    vi.useFakeTimers();
    try {
      const sent: string[] = [];
      const q = new ReplyQueue((d) => void sent.push(d), 1000);
      q.slot();
      vi.advanceTimersByTime(500);
      q.slot();
      q.send('typed');
      vi.setSystemTime(Date.now() - 3_600_000);
      vi.advanceTimersByTime(1000);
      expect(sent).toEqual(['typed']);
    } finally {
      vi.useRealTimers();
    }
  });
});
