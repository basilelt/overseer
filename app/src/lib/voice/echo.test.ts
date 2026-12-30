import { beforeEach, describe, expect, it, vi } from 'vitest';
import { BRIEF_MS, ECHO_TAIL_MS, EchoGuard, MAX_ALIGN_WORDS, ONSET_MS, stripEcho } from './echo';

const LOGIN = 'I added the regression test in the login test file. It fails on the old code and passes with the fix. Do you want me to open a pull request for this change?';
const CI = 'Sure. The slowest step is the dependency install, which takes about four minutes because the cache key changes on every commit. I will pin the lock file hash so the cache is reused.';
const PR = 'Done. The pull request is open and the checks are running. I will tell you as soon as they finish.';
const FIX = 'I found the bug in the date parser. Should I fix it and commit it, or do you want to look first?';
const DB = 'We can store it in Postgres or in SQLite. Which one do you prefer?';

let t = 0;
beforeEach(() => (t = 0));

/** What becomes of `text`, whose sound starts `at` ms into the reply and goes on `after` ms once the reply is cut. */
function hear(reply: string, text: string, { at = 5000, after = 1000, ended = false } = {}) {
  const g = new EchoGuard(() => t);
  t = 1000;
  g.begin(reply);
  t = 1000 + at + (ended ? 0 : 300);
  g.end();
  return g.judge(text, { from: 1000 + at + (ended ? 100 : 0), after });
}

describe('a person who answers with the words of the reply', () => {
  const PAIRS: [string, string][] = [
    [FIX, 'Yes fix it'],
    [FIX, 'Yes, commit it'],
    [FIX, 'Fix it and commit it'],
    [FIX, 'I want to look first'],
    [FIX, 'No, I want to look at the date parser first'],
    [DB, 'Postgres'],
    [DB, 'In Postgres'],
    [DB, 'We can store it in SQLite'],
    [LOGIN, 'No, do not open a pull request for this change'],
    [LOGIN, 'Open a pull request for this change'],
    [LOGIN, 'It fails on the old code'],
    [CI, 'Do not pin the lock file hash'],
    [CI, 'The cache key changes on every commit?'],
    [PR, 'Tell me as soon as they finish'],
    [PR, 'The checks are running, so wait'],
  ];

  it.each(PAIRS)('over %j, %j is sent whole', (reply, said) => {
    expect(hear(reply, said)).toEqual({ text: said, ignored: '' });
  });

  it.each(PAIRS)('right after %j, %j is sent whole', (reply, said) => {
    expect(hear(reply, said, { ended: true })).toEqual({ text: said, ignored: '' });
    expect(hear(reply, said, { at: 5000 + ECHO_TAIL_MS, ended: true, after: 0 })).toEqual({ text: said, ignored: '' });
  });

  it.each(['Yes', 'No.', 'Stop.', 'Wait.', 'Yes please.', 'No, stop.', 'Stop it now.'])('the short answer %j goes through at any moment', (said) => {
    for (const reply of [LOGIN, CI, PR, FIX, DB])
      for (const at of [200, 3000]) for (const ended of [true, false]) expect(hear(reply, said, { at, ended, after: 100 })).toEqual({ text: said, ignored: '' });
  });

  it('loses nothing even when the filter is wrong: it is handed back to be sent', () => {
    for (const [reply, said] of PAIRS)
      for (const at of [100, 2000, 6000]) {
        const j = hear(reply, said, { at, after: 0 });
        expect(j.text || j.ignored).toBe(said);
      }
  });
});

describe('the reply heard back through the microphone', () => {
  it.each([
    [LOGIN, 'I edit.'],
    [LOGIN, 'I had it.'],
    [LOGIN, 'I added the rigor.'],
    [PR, 'On.'],
    [PR, 'appointment.'],
    [PR, 'Thank you very much.'],
    [PR, 'I hope you enjoyed this video. Thank you very much.'],
    [CI, 'Sure.'],
  ])('does not send the start of %j heard as %j, and shows it instead', (reply, heard) => {
    expect(hear(reply, heard, { at: 100, after: 100 })).toEqual({ text: '', ignored: heard });
  });

  it('does not send a few words of the sentence being spoken', () => {
    expect(hear(PR, 'checks are running', { at: 3000, after: 100 })).toEqual({ text: '', ignored: 'checks are running' });
    expect(hear(PR, 'checks are running', { at: 3000, after: BRIEF_MS + 50 }).text).toBe('checks are running');
  });

  it.each([
    [FIX, 'you want.', 4573, 320],
    [DB, 'or in this.', 2212, 220],
    [PR, "We're running.", 3228, 180],
    [FIX, 'should I think?', 2642, 260],
  ])('does not send the scrap of %j heard as %j on a real loopback', (reply, heard, at, after) => {
    expect(hear(reply, heard, { at, after }).ignored).toBe(heard);
  });

  it.each([
    [FIX, 'Fix it'],
    [FIX, 'Commit it'],
    [DB, 'Postgres'],
    [PR, 'Use staging'],
    [PR, 'Wait, running?'],
  ])('sends a quick answer over %j: %j', (reply, said) => {
    expect(hear(reply, said, { at: 3000, after: 200 }).text).toBe(said);
  });

  it('does not send the last words that ring on when the reply ends', () => {
    expect(hear(PR, 'soon as they finish.', { ended: true, after: 100 })).toEqual({ text: '', ignored: 'soon as they finish.' });
  });

  it('keeps a real order spoken as the reply starts', () => {
    const said = 'Stop everything and revert the last commit on the login branch.';
    expect(hear(PR, said, { at: 100 }).text).toBe(said);
    expect(hear(PR, 'Use the staging one', { at: 100 }).text).toBe('Use the staging one');
  });

  it('leaves alone what was said long after the reply or without one', () => {
    expect(new EchoGuard(() => 0).judge(' Thank you. ', { from: 0, after: 0 })).toEqual({ text: 'Thank you.', ignored: '' });
    expect(hear(PR, 'Thank you very much.', { at: 60_000, ended: true, after: 0 }).text).toBe('Thank you very much.');
  });

  it('counts from the moment the voice is heard, not from the request', () => {
    const g = new EchoGuard(() => t);
    g.begin(LOGIN);
    t = 5000;
    g.started();
    t = 5300;
    g.end();
    t = 90_000;
    g.end();
    g.started();
    expect(g.judge('I edit.', { from: 5000 + ONSET_MS - 1300, after: 0 }).ignored).toBe('I edit.');
    expect(g.judge('I edit.', { from: 5300 + ECHO_TAIL_MS, after: 0 }).text).toBe('I edit.');
  });

  it('uses the wall clock by default', () => {
    vi.useFakeTimers();
    vi.setSystemTime(5000);
    const g = new EchoGuard();
    g.begin(PR);
    expect(g.judge('On.', { from: 5100, after: 0 }).ignored).toBe('On.');
    vi.useRealTimers();
  });
});

describe('stripEcho on transcripts captured from the desktop loopback rig', () => {
  it.each([
    [LOGIN, 'I added the regression test in the login test file. It fails on the URL code and passes with a fix. Do you want me to open a pull request for this change? I added the regression test in the login test file.'],
    [CI, 'Sure, the slowest step is the dependency install, which takes about 4 minutes because the cache queue changes on every commit. I will pin the lock file hash so the cache is reused.'],
    [PR, 'Done, the pull request is open and the checks are running. I will tell you as soon as I finish.'],
  ])('drops a whole reply heard back through the microphone', (spoken, heard) => {
    expect(stripEcho(heard, spoken)).toBe('');
  });

  it('keeps the interjection that precedes the echo', () => {
    const out = stripEcho('Wait, stop the slope in the wrong file. The install, which takes about 4 minutes because the cache cube changes on every commit. I will pin the lock file hash so the cache is reused.', CI);
    expect(out).toMatch(/^Wait, stop/);
    expect(out).not.toMatch(/minutes|commit|hash/);
  });

  it('keeps a question asked over the reply', () => {
    const out = stripEcho('Actually, can you also run later? Dependency install which takes about 4 minutes because the cache queue changes on every commit. I will pin the lock file hash so the cache is reused.', CI);
    expect(out).toBe('Actually, can you also run later?');
  });

  it('drops a stray word next to a long echo', () => {
    expect(stripEcho('on, the pull request is open and the checks are running.', PR)).toBe('');
  });

  it('ignores punctuation, case and accents when comparing', () => {
    expect(stripEcho('DONE the PULL-request is open, and the checks are RUNNING!', PR)).toBe('');
    expect(stripEcho('Déjà vu déjà vu déjà vu déjà vu', 'deja vu deja vu deja vu deja vu')).toBe('');
  });

  it('drops a reply repeated three times', () => {
    expect(stripEcho('Do you want me to run the tests now, yes or no? '.repeat(3), 'It is ready. Do you want me to run the tests now, yes or no?')).toBe('');
  });
});

describe('stripEcho does not rewrite what the user said', () => {
  const R1 = 'I updated the login handler so that it checks the token before it reads the session. Do you want me to run the tests now, yes or no? I can also stop here and let you review the change in the other file first.';

  it.each([
    'Hold on, the token is in the session, do not change it.',
    'Wait, can you check the session file before you run it?',
    'Yes please.',
    'run the tests in the other repo and open it please',
    'Thank you, now run the tests in the login module.',
    'Let you review the change in the other file? No, do it now.',
  ])('keeps %j whole', (said) => {
    expect(stripEcho(said, R1)).toBe(said);
  });

  it('leaves a transcript alone when nothing was spoken', () => {
    expect(stripEcho('  fix the bug ', '')).toBe('fix the bug');
    expect(stripEcho('  ', PR)).toBe('');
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
    expect(stripEcho(`${PR} ${tail}`, PR)).toBe(tail);
  });

  it('removes an echo that sits in the tail of a long utterance and keeps the rest', () => {
    const head = words(MAX_ALIGN_WORDS * 2, 'head');
    expect(stripEcho(`${head} ${PR}`, PR)).toBe(head);
  });

  it('removes echoes at both ends of a long utterance and keeps the middle', () => {
    const mid = words(MAX_ALIGN_WORDS, 'mid');
    expect(stripEcho(`${PR} ${mid} ${PR}`, PR)).toBe(mid);
  });
});
