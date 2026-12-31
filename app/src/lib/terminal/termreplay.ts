import { version as own } from '../../../package.json';

const CURSOR = /\x1b\[\d+;\d+R/g;
const DAEMON_ANSWERED = /\x1b\[(?:0n|[?>][\d;]*c)/g;
const DAEMON_ANSWERED_BEFORE_1_0 = /\x1b\[\?[\d;]*c/g;

export function answersEveryReport(daemon: string | undefined): boolean {
  return daemon === own || !/^v?0\./.test(daemon ?? '');
}

export interface ReplayGuard {
  begin(): void;
  /** The daemon says how many bytes it replays. */
  expect(bytes: number): void;
  /** A chunk that runs past the end of the replay, cut there: the rest is live. */
  split(bytes: Uint8Array): Uint8Array[];
  chunk(bytes: number): void;
  /** Whether more of the replay follows the last chunk; undefined when the daemon did not say. */
  more(): boolean | undefined;
  stop(): void;
  strip(input: string): string;
  replaying(): boolean;
  dispose(): void;
}

export function replayGuard(settleMs = 150, now: () => number = Date.now, daemon: () => string | undefined = () => undefined): ReplayGuard {
  let replaying = false;
  let left: number | undefined;
  let last = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;

  const arm = (wait: number) => {
    timer = setTimeout(() => {
      timer = undefined;
      if (left) return;
      const idle = now() - last;
      if (idle >= settleMs) replaying = false;
      else arm(settleMs - idle);
    }, wait);
  };

  return {
    begin() {
      clearTimeout(timer);
      replaying = true;
      left = undefined;
      last = now();
      arm(settleMs);
    },
    expect(bytes) {
      replaying = true;
      left = bytes;
      last = now();
      if (timer === undefined) arm(settleMs);
    },
    split: (bytes) => (left && left < bytes.length ? [bytes.subarray(0, left), bytes.subarray(left)] : [bytes]),
    chunk(bytes) {
      if (!replaying) return;
      if (left === 0) {
        replaying = false;
        clearTimeout(timer);
        timer = undefined;
        return;
      }
      if (left !== undefined) left = Math.max(0, left - bytes);
      last = now();
      if (timer === undefined) arm(settleMs);
    },
    more: () => (left === undefined ? undefined : left > 0),
    stop() {
      if (!left) return;
      left = 0;
      replaying = false;
      clearTimeout(timer);
      timer = undefined;
    },
    strip: (input) => {
      if (!input.includes('\x1b[')) return input;
      if (replaying) return input.replace(DAEMON_ANSWERED, '').replace(CURSOR, '');
      return input.replace(answersEveryReport(daemon()) ? DAEMON_ANSWERED : DAEMON_ANSWERED_BEFORE_1_0, '');
    },
    replaying: () => replaying,
    dispose() {
      clearTimeout(timer);
      timer = undefined;
      replaying = false;
    },
  };
}

export const REPLAY_FRAME = 64 * 1024;

export interface ReplayPaint {
  begin(): void;
  up(more?: boolean): void;
  chunk(bytes: number, more?: boolean): void;
  end(): void;
}

// A paint between two frames of a terminal's history draws rows the next frame scrolls away, so
// paints are held from the start of an attach until the end of the replay or the cap. A daemon
// before 1.0 does not say where the replay ends: there a frame under 64 KiB or a pause ends it.
export function replayPaint(hold: () => void, release: () => void, quietMs = 60, maxMs = 1000): ReplayPaint {
  let held = false;
  let quiet: ReturnType<typeof setTimeout> | undefined;
  let cap: ReturnType<typeof setTimeout> | undefined;

  const end = () => {
    if (!held) return;
    held = false;
    clearTimeout(quiet);
    clearTimeout(cap);
    release();
  };
  const arm = () => {
    clearTimeout(quiet);
    quiet = setTimeout(end, quietMs);
  };

  return {
    begin() {
      clearTimeout(quiet);
      clearTimeout(cap);
      held = true;
      hold();
      cap = setTimeout(end, maxMs);
    },
    up(more) {
      if (held && !more) arm();
    },
    chunk(bytes, more) {
      if (!held) return;
      if (more) clearTimeout(quiet);
      else if (more === false || bytes < REPLAY_FRAME) end();
      else arm();
    },
    end,
  };
}
