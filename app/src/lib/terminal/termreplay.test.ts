import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { version as own } from '../../../package.json';
import { REPLAY_FRAME, answersEveryReport, replayGuard, replayPaint } from './termreplay';

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

const CPR = '\x1b[24;1R';

describe('replayGuard', () => {
  it('reports whether a replay is in progress', () => {
    vi.useFakeTimers();
    const g = replayGuard(100);
    expect(g.replaying()).toBe(false);
    g.begin();
    expect(g.replaying()).toBe(true);
    vi.advanceTimersByTime(150);
    expect(g.replaying()).toBe(false);
    g.dispose();
    vi.useRealTimers();
  });

  it('drops the terminal reports xterm answers to replayed queries', () => {
    const g = replayGuard(100);
    g.begin();
    expect(g.strip(CPR)).toBe('');
    expect(g.strip('\x1b[0n')).toBe('');
    expect(g.strip('\x1b[?62;4c')).toBe('');
  });

  it('never forwards the replies the daemon already gives', () => {
    const g = replayGuard(100);
    expect(g.strip('\x1b[?62;22c')).toBe('');
    expect(g.strip('\x1b[>1;10;0c')).toBe('');
    expect(g.strip('\x1b[0n')).toBe('');
    expect(g.strip(CPR)).toBe(CPR);
    expect(g.strip('\x1b[1;2R')).toBe('\x1b[1;2R');
    expect(g.strip('c')).toBe('c');
  });

  it('lets the terminal answer what a daemon before 1.0 leaves unanswered', () => {
    let version: string | undefined = '0.40.4';
    const g = replayGuard(100, Date.now, () => version);
    const all = '\x1b[?62;22c\x1b[>1;10;0c\x1b[0n';
    expect(g.strip(all)).toBe('\x1b[>1;10;0c\x1b[0n');
    g.begin();
    expect(g.strip(all)).toBe('');
    vi.advanceTimersByTime(100);
    version = '1.0.0';
    expect(g.strip(all)).toBe('');
    version = undefined;
    expect(g.strip(all)).toBe('');
  });

  it('trusts a daemon of its own version, even before 1.0', () => {
    expect(answersEveryReport(own)).toBe(true);
    expect(answersEveryReport('0.39.0')).toBe(false);
    expect(answersEveryReport('1.0.0')).toBe(true);
  });

  it('strips each report out of several answered at once and keeps the rest', () => {
    const g = replayGuard(100);
    const all = `\x1b[?62;22c\x1b[>1;10;0c\x1b[0n${CPR}`;
    expect(g.strip(all)).toBe(CPR);
    g.begin();
    expect(g.strip(all)).toBe('');
    expect(g.strip(`a${all}b`)).toBe('ab');
  });

  it('lets typed input through during the replay', () => {
    const g = replayGuard(100);
    g.begin();
    expect(g.strip('a')).toBe('a');
    expect(g.strip('\x1b[A')).toBe('\x1b[A');
    expect(g.strip('\r')).toBe('\r');
  });

  it('lets live reports through once the replay has gone quiet', () => {
    const g = replayGuard(100);
    g.begin();
    vi.advanceTimersByTime(100);
    expect(g.strip(CPR)).toBe(CPR);
    expect(g.strip('\x1b[?62;22c')).toBe('');
  });

  it('stays closed while replay chunks keep arriving', () => {
    const g = replayGuard(100);
    g.begin();
    vi.advanceTimersByTime(80);
    g.chunk(1);
    vi.advanceTimersByTime(80);
    expect(g.strip(CPR)).toBe('');
    vi.advanceTimersByTime(30);
    expect(g.strip(CPR)).toBe(CPR);
  });

  it('lasts as long as the daemon said, however slowly the bytes come, and no longer', () => {
    const g = replayGuard(100);
    g.begin();
    expect(g.more()).toBeUndefined();
    g.expect(10);
    vi.advanceTimersByTime(500);
    expect(vi.getTimerCount()).toBe(0);
    g.chunk(4);
    expect([g.replaying(), g.more()]).toEqual([true, true]);
    vi.advanceTimersByTime(500);
    expect(g.strip(CPR)).toBe('');
    g.chunk(8);
    expect([g.replaying(), g.more()]).toEqual([true, false]);
    vi.advanceTimersByTime(99);
    expect(g.replaying()).toBe(true);
    vi.advanceTimersByTime(1);
    expect(g.replaying()).toBe(false);
    g.begin();
    expect(g.more()).toBeUndefined();
  });

  it('takes the first bytes after the end for live output', () => {
    const g = replayGuard(100);
    g.begin();
    g.expect(10);
    g.chunk(10);
    expect(g.replaying()).toBe(true);
    g.chunk(1);
    expect([g.replaying(), g.strip(CPR), vi.getTimerCount()]).toEqual([false, CPR, 0]);
    g.begin();
    g.expect(0);
    g.chunk(1);
    expect(g.replaying()).toBe(false);
  });

  it('cuts a chunk that carries the end of the replay and live output', () => {
    const g = replayGuard(100);
    const sizes = (n: number) => g.split(new Uint8Array(n)).map((b) => b.length);
    g.begin();
    expect(sizes(15)).toEqual([15]);
    g.expect(10);
    expect(sizes(15)).toEqual([10, 5]);
    expect(sizes(10)).toEqual([10]);
    g.chunk(4);
    expect(sizes(7)).toEqual([6, 1]);
    g.chunk(6);
    expect(sizes(7)).toEqual([7]);
  });

  it('waits for the size of a connection that takes longer to open than the pause that ends a replay', () => {
    const g = replayGuard(100);
    g.begin();
    vi.advanceTimersByTime(3000);
    expect(g.replaying()).toBe(false);
    g.expect(10);
    g.chunk(5);
    expect([g.replaying(), g.more()]).toEqual([true, true]);
    expect(g.strip(CPR)).toBe('');
    g.chunk(5);
    vi.advanceTimersByTime(100);
    expect([g.replaying(), vi.getTimerCount()]).toEqual([false, 0]);
    g.begin();
    vi.advanceTimersByTime(3000);
    g.expect(0);
    vi.advanceTimersByTime(100);
    expect([g.replaying(), vi.getTimerCount()]).toEqual([false, 0]);
  });

  it('ends when the connection drops half way, and an empty replay ends like a quiet one', () => {
    const g = replayGuard(100);
    g.begin();
    g.expect(10);
    g.chunk(5);
    g.stop();
    expect([g.replaying(), g.more(), vi.getTimerCount()]).toEqual([false, false, 0]);
    g.begin();
    g.expect(0);
    vi.advanceTimersByTime(100);
    expect(g.replaying()).toBe(false);
  });

  it('allows everything before the first attach and after dispose', () => {
    const g = replayGuard(100);
    expect(g.strip(CPR)).toBe(CPR);
    g.begin();
    g.dispose();
    expect(g.strip(CPR)).toBe(CPR);
    expect(vi.getTimerCount()).toBe(0);
  });

  it('restarts the window on every attach with a single timer', () => {
    const g = replayGuard(100);
    g.begin();
    g.begin();
    expect(vi.getTimerCount()).toBe(1);
    vi.advanceTimersByTime(100);
    g.begin();
    expect(g.strip(CPR)).toBe('');
  });
});

describe('replayPaint', () => {
  function setup() {
    const log: string[] = [];
    const p = replayPaint(
      () => log.push('hold'),
      () => log.push('release'),
      60,
      1000,
    );
    return { log, p };
  }

  it('holds the paints from the attach to the short frame that ends the replay', () => {
    const { log, p } = setup();
    p.begin();
    p.up();
    p.chunk(REPLAY_FRAME);
    vi.advanceTimersByTime(40);
    p.chunk(REPLAY_FRAME);
    vi.advanceTimersByTime(40);
    expect(log).toEqual(['hold']);
    p.chunk(120);
    expect(log).toEqual(['hold', 'release']);
    expect(vi.getTimerCount()).toBe(0);
  });

  it('waits for the end the daemon gave, whatever the size of the frames and the pauses', () => {
    const { log, p } = setup();
    p.begin();
    p.up(true);
    vi.advanceTimersByTime(300);
    p.chunk(6000, true);
    p.up(true);
    vi.advanceTimersByTime(300);
    p.chunk(6000, true);
    expect(log).toEqual(['hold']);
    p.chunk(REPLAY_FRAME, false);
    expect(log).toEqual(['hold', 'release']);
    p.begin();
    p.chunk(6000, true);
    vi.advanceTimersByTime(1000);
    expect(log).toEqual(['hold', 'release', 'hold', 'release']);
  });

  it('releases after a pause when the replay ends on a full frame or is empty', () => {
    const { log, p } = setup();
    p.begin();
    p.up();
    p.chunk(REPLAY_FRAME);
    vi.advanceTimersByTime(59);
    expect(log).toEqual(['hold']);
    vi.advanceTimersByTime(1);
    expect(log).toEqual(['hold', 'release']);
    p.begin();
    p.up();
    vi.advanceTimersByTime(60);
    expect(log).toEqual(['hold', 'release', 'hold', 'release']);
  });

  it('never holds longer than the cap while the attach is pending', () => {
    const { log, p } = setup();
    p.begin();
    vi.advanceTimersByTime(999);
    expect(log).toEqual(['hold']);
    vi.advanceTimersByTime(1);
    expect(log).toEqual(['hold', 'release']);
    expect(vi.getTimerCount()).toBe(0);
  });

  it('releases once when the connection drops and ignores live output afterwards', () => {
    const { log, p } = setup();
    p.up();
    p.chunk(REPLAY_FRAME);
    p.end();
    expect(log).toEqual([]);
    p.begin();
    p.end();
    p.end();
    p.chunk(REPLAY_FRAME);
    vi.advanceTimersByTime(2000);
    expect(log).toEqual(['hold', 'release']);
  });

  it('starts over on a new attach with one cap timer', () => {
    const { log, p } = setup();
    p.begin();
    p.up();
    p.begin();
    expect(vi.getTimerCount()).toBe(1);
    vi.advanceTimersByTime(1000);
    expect(log).toEqual(['hold', 'hold', 'release']);
  });
});
