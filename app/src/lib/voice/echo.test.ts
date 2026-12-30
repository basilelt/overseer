import { beforeEach, describe, expect, it, vi } from 'vitest';
import { ECHO_TAIL_MS, EchoGuard, MAX_ALIGN_WORDS, ONSET_MS, stripEcho } from './echo';

const LOGIN = 'I added the regression test in the login test file. It fails on the old code and passes with the fix. Do you want me to open a pull request for this change?';
const CI = 'Sure. The slowest step is the dependency install, which takes about four minutes because the cache key changes on every commit. I will pin the lock file hash so the cache is reused.';
const PR = 'Done. The pull request is open and the checks are running. I will tell you as soon as they finish.';

describe('stripEcho on transcripts captured from the desktop loopback rig', () => {
  it.each([
    [LOGIN, 'I added the regression test in the login test file. It fails on the URL code and passes with a fix. Do you want me to open a pull request for this change? I added the regression test in the login test file.'],
    [CI, 'Sure, the slowest step is the dependency install, which takes about 4 minutes because the cache queue changes on every commit. I will pin the lock file hash so the cache is reused.'],
    [PR, 'Done, the pull request is open and the checks are running. I will tell you as soon as I finish.'],
  ])('drops a whole reply heard back through the microphone', (spoken, heard) => {
    expect(stripEcho(heard, spoken)).toBe('');
  });

  it.each([
    [LOGIN, 'I edit.'],
    [LOGIN, 'I added the rigor.'],
    [LOGIN, 'I added the record.'],
    [PR, "We're running."],
    [PR, 'I will tell you as soon as they finish.'],
  ])('drops the garbled fragment heard when the reply starts (%#)', (spoken, heard) => {
    expect(stripEcho(heard, spoken)).toBe('');
  });

  it.each(['Thank you very much.', 'Thanks for watching.', 'You', 'Bye.', 'I hope you enjoyed this video. Thank you very much.', 'Please subscribe to my channel.'])('drops the recognizer hallucination %j while the reply plays', (heard) => {
    expect(stripEcho(heard, LOGIN)).toBe('');
  });
});

describe('stripEcho keeps what the user says over the reply', () => {
  it('keeps the interjection that precedes the echo', () => {
    const out = stripEcho('Wait, stop the slope in the wrong file. The install, which takes about 4 minutes because the cache cube changes on every commit. I will pin the lock file hash so the cache is reused.', CI);
    expect(out).toMatch(/^Wait, stop/);
    expect(out).not.toMatch(/install|commit|hash/);
  });

  it('keeps a question asked over the reply', () => {
    const out = stripEcho('Actually, can you also run later? Dependency install which takes about 4 minutes because the cache queue changes on every commit. I will pin the lock file hash so the cache is reused.', CI);
    expect(out).toBe('Actually, can you also run later?');
  });

  it('keeps the words around an echoed sentence', () => {
    const out = stripEcho('Wait, I have a regression. That is no longer a file. It fails on the URL code and passes with a fix. Do you want me to open a pull request for this change?', LOGIN);
    expect(out).toMatch(/^Wait, I have a regression/);
    expect(out).not.toMatch(/pull request|passes/);
  });

  it.each(['Yes please open it.', 'Wait, stop.', 'No, use the staging database.', 'Stop', 'Actually, run the linter first.'])('leaves the interjection %j alone', (said) => {
    expect(stripEcho(said, PR)).toBe(said);
  });

  it('drops a stray word next to a long echo', () => {
    expect(stripEcho('on, the pull request is open and the checks are running.', PR)).toBe('');
  });

  it('keeps a real request that starts with thanks', () => {
    const said = 'Thank you, now run the tests in the login module.';
    expect(stripEcho(said, PR)).toBe(said);
  });

  it('leaves a transcript alone when nothing was spoken', () => {
    expect(stripEcho('  fix the bug ', '')).toBe('fix the bug');
  });

  it('ignores punctuation, case and accents when comparing', () => {
    expect(stripEcho('DONE the PULL-request is open, and the checks are RUNNING!', PR)).toBe('');
    expect(stripEcho('Déjà vu déjà vu déjà vu', 'deja vu deja vu deja vu')).toBe('');
  });

  it('does not treat scattered common words as echo', () => {
    const said = 'run the tests in the other repo and open it please';
    expect(stripEcho(said, PR)).toBe(said);
  });
});

describe('stripEcho does not rewrite what the user said', () => {
  const R1 = 'I updated the login handler so that it checks the token before it reads the session. Do you want me to run the tests now, yes or no? I can also stop here and let you review the change in the other file first.';
  const R2 = 'Done. The build passes and the tests are green.';

  it.each([
    'Hold on, the token is in the session, do not change it.',
    'Wait, can you check the session file before you run it?',
  ])('keeps %j whole', (said) => {
    expect(stripEcho(said, R1)).toBe(said);
  });

  it.each(['Yes', 'No.', 'Stop.', 'Yes please.', 'No, stop.', 'Wait.'])('keeps the short answer %j', (said) => {
    expect(stripEcho(said, R1)).toBe(said);
  });

  it('drops a reply repeated three times', () => {
    expect(stripEcho('Do you want me to run the tests now, yes or no? '.repeat(3), R1)).toBe('');
  });
});

describe('EchoGuard', () => {
  let t = 0;
  const now = () => t;
  beforeEach(() => (t = 1000));

  it('filters an utterance that overlaps the playback', () => {
    const g = new EchoGuard(now);
    g.begin(PR);
    expect(g.filter('I will tell you as soon as they finish.', 1200, 2500)).toBe('');
  });

  it('filters during the tail after the playback ended', () => {
    const g = new EchoGuard(now);
    g.begin(PR);
    t = 5000;
    g.end();
    expect(g.filter('The pull request is open and the checks are running.', 4800, 5300)).toBe('');
  });

  it('drops a short utterance that starts the moment the reply starts, whatever it was recognized as', () => {
    const g = new EchoGuard(now);
    g.begin(PR);
    expect(g.filter('On.', 1100, 2300)).toBe('');
    expect(g.filter('Stop it now.', 1100, 2300)).toBe('');
  });

  it('keeps a short interruption that comes after the onset of the reply', () => {
    const g = new EchoGuard(now);
    g.begin(PR);
    expect(g.filter('Stop it now.', 1000 + ONSET_MS + 100, 4000)).toBe('Stop it now.');
  });

  it('keeps a long utterance that starts with the reply', () => {
    const g = new EchoGuard(now);
    g.begin(PR);
    const said = 'Stop everything and revert the last commit on the login branch.';
    expect(g.filter(said, 1100, 6000)).toBe(said);
  });

  it('keeps an utterance that started after the playback and its tail', () => {
    const g = new EchoGuard(now);
    g.begin(PR);
    t = 5000;
    g.end();
    const said = 'Yes, open the pull request and run the checks.';
    expect(g.filter(said, 5000 + ECHO_TAIL_MS + 50, 8000)).toBe(said);
  });

  it('keeps an utterance that ended before the playback began', () => {
    const g = new EchoGuard(now);
    t = 9000;
    g.begin(PR);
    expect(g.filter('Thank you very much.', 6000, 8000)).toBe('Thank you very much.');
  });

  it('does nothing before anything was spoken', () => {
    expect(new EchoGuard(now).filter('Thank you.', 0, 10)).toBe('Thank you.');
  });

  it('keeps the first end time when the playback is stopped twice', () => {
    const g = new EchoGuard(now);
    g.begin(PR);
    t = 2000;
    g.end();
    t = 90_000;
    g.end();
    expect(g.overlaps(2000 + ECHO_TAIL_MS + 100, 3000)).toBe(false);
  });

  it('uses the wall clock by default', () => {
    vi.useFakeTimers();
    vi.setSystemTime(5000);
    const g = new EchoGuard();
    g.begin(PR);
    expect(g.overlaps(4900, 5100)).toBe(true);
    vi.useRealTimers();
  });
});

describe('stripEcho on very long transcripts', () => {
  const words = (n: number, tag = 'w') => Array.from({ length: n }, (_, i) => `${tag}${i}x`).join(' ');

  it('keeps every word of a long utterance that has no echo', () => {
    const text = words(MAX_ALIGN_WORDS * 3);
    expect(stripEcho(text, LOGIN)).toBe(text);
  });

  it('still removes an echo that sits in the aligned head and keeps the tail', () => {
    const tail = words(MAX_ALIGN_WORDS, 'tail');
    expect(stripEcho(`${PR} ${tail}`.replace(/\s+/g, ' '), PR)).toBe(tail);
  });

  it('removes an echo that sits in the tail of a long utterance and keeps the rest', () => {
    const head = words(MAX_ALIGN_WORDS * 2, 'head');
    expect(stripEcho(`${head} ${PR}`.replace(/\s+/g, ' '), PR)).toBe(head);
  });

  it('removes echoes at both ends of a long utterance and keeps the middle', () => {
    const mid = words(MAX_ALIGN_WORDS, 'mid');
    expect(stripEcho(`${PR} ${mid} ${PR}`.replace(/\s+/g, ' '), PR)).toBe(mid);
  });

  it('keeps a normal short utterance untouched', () => {
    expect(stripEcho('Open the settings page please', LOGIN)).toBe('Open the settings page please');
  });
});
