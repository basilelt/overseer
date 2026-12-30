import { beforeEach, describe, expect, it, vi } from 'vitest';
import { BRIEF_MS, cutsIn, ECHO_TAIL_MS, EchoGuard, LEAD_MS, ONSET_MS } from './echo';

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

  it.each([
    [CI, 'Do not pin the lock file hash so the cache is reused'],
    [CI, 'Pin the lock file hash so the cache is reused'],
    [LOGIN, 'It fails on the new code and passes with the fix'],
    ['Je peux lancer les tests et ouvrir une pull request sur la branche principale. Tu veux que je le fasse ?', 'Oui lance les tests et ouvre une pull request sur la branche principale'],
    ['Ich kann die Tests starten und danach einen Pull Request auf den Hauptzweig öffnen.', 'Nein, die Tests starten und danach einen Pull Request auf den Hauptzweig öffnen'],
    ['Ich kann die Tests starten und danach einen Pull Request auf den Hauptzweig öffnen.', 'Ja, die Tests starten und danach einen Pull Request auf den Entwicklungszweig öffnen'],
    [PR, `${PR} That is what you said, now prove it.`],
  ])('over %j, the long answer %j is sent whole at any moment', (reply, said) => {
    for (const at of [100, 1000, 5000]) expect(hear(reply, said, { at })).toEqual({ text: said, ignored: '' });
  });

  it.each(['Go ahead', 'Do it', 'Oui', 'Non', 'Arrête', "D'accord", 'Nein', 'Ja bitte', 'Sí', 'Espera'])('the quick answer %j goes through as the reply starts', (said) => {
    for (const reply of [LOGIN, CI, PR, FIX, DB]) expect(hear(reply, said, { at: 100, after: 100 }).text).toBe(said);
  });

  it('takes what began before the voice was heard for the user', () => {
    const g = new EchoGuard(() => t);
    t = 1000;
    g.begin(LOGIN);
    t = 3000;
    g.started();
    expect(g.judge('Use staging', { from: 3000 - LEAD_MS - 1, after: 0 }).text).toBe('Use staging');
    expect(g.judge('Use staging', { from: 3000, after: 0 }).ignored).toBe('Use staging');
  });

  it('loses nothing even when the filter is wrong: it is handed back to be sent', () => {
    for (const [reply, said] of PAIRS)
      for (const at of [100, 2000, 6000]) {
        const j = hear(reply, said, { at, after: 0 });
        expect(j.text || j.ignored).toBe(said);
      }
  });
});

it('knows the words people cut in with', () => {
  expect(['Stop.', 'No, wait', 'Arrête !'].map(cutsIn)).toEqual([true, true, true]);
  expect(['Good night.', 'I edit.', ''].map(cutsIn)).toEqual([false, false, false]);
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
    [PR, "I'll see you guys next time."],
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
    [PR, 'on the.', 736, 320],
    [LOGIN, 'I added the right.', 694, 400],
    [CI, 'Sure.', 696, 340],
    ['Nice work, the build is green on every platform and the release notes are ready.', 'Nice work.', 650, 280],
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

  it('does not send a longer scrap with a word misheard, but sends one that ends on a word of the user', () => {
    expect(hear(CI, 'the dependency instal which takes', { at: 3000, after: 200 }).ignored).toBe('the dependency instal which takes');
    expect(hear(CI, 'dependency install which takes staging', { at: 3000, after: 200 }).text).toBe('dependency install which takes staging');
  });

  const BUILD = 'The build is green. I moved every fixture into the shared folder and updated the login tests.';
  const MERGE = 'I will merge the branch into main and then run the tests on the login module before the release.';
  it.each([
    [BUILD, 'build is stop', 1000],
    [BUILD, 'is green wait', 1100],
    [BUILD, 'green I no', 1200],
    [BUILD, 'build is no revert it', 900],
    [BUILD, 'fixture into skip the tests', 3000],
    [BUILD, 'moved every fixture into the skip the tests', 3000],
    [BUILD, 'moved every fixture into the drop the folder', 3000],
    [MERGE, "don't merge the branch", 3000],
  ])('sends a command caught together with the words of %j: %j', (reply, heard, at) => {
    for (const after of [100, 300]) expect(hear(reply, heard, { at, after }).text).toBe(heard);
  });

  it.each([
    ['The server stopped because the disk is full.', 'the server stop'],
    ['I skipped the slow tests on this branch.', 'I skip the slow'],
    ['The page waits for the daemon to answer.', 'the page wait for'],
    ['Now the build is green on every platform.', 'No, the build is'],
    ['I know the cause of the crash.', 'I no the cause'],
    ['I do not see the error any more.', "I don't see the error"],
    ['La page attend la réponse du serveur.', 'la page attends la'],
  ])('does not take the misheard start of %j for a refusal: %j', (reply, heard) => {
    expect(hear(reply, heard, { at: 300, after: 60 }).ignored).toBe(heard);
  });

  it.each([
    ['The node server restarts after every change.', 'the node server no', 800],
    ['I updated node and restarted the server.', 'I updated node no', 700],
    ['Now the build is green on every platform.', 'now the build no', 700],
    ['I stopped the server and cleaned the cache.', 'I stopped the stop', 700],
    ['The page waits for the daemon to answer.', 'the page waits wait', 800],
    ["It is not merged yet, I can merge it.", "is not merged don't", 800],
  ])('sends a refusal after words of %j that sound like it: %j', (reply, heard, at) => {
    expect(hear(reply, heard, { at, after: 100 }).text).toBe(heard);
  });

  it.each([
    ['only the login module', 1600],
    ['before the release', 1600],
    ['merge the branch', 6000],
  ])('sends a short answer made of words the reply is not at: %j', (said, at) => {
    expect(hear(MERGE, said, { at, after: 300 }).text).toBe(said);
  });

  it.each([
    ['Done the yes', 900],
    ['The pull request okay', 1000],
    ['The pull request merge it', 1000],
    ['the checks are yes', 2500],
    ['The pull request approve it', 1000],
    ['Done merge it', 900],
    ['The pull request right', 1000],
  ])('sends an answer or an order caught after the words of the reply: %j', (heard, at) => {
    for (const after of [100, 300]) expect(hear(PR, heard, { at, after }).text).toBe(heard);
  });

  it.each([
    ['I fixed 3 bugs in the login module and pushed the branch.', 'I fixed three bugs', 1000],
    ['I fixed three bugs in the login module and pushed the branch.', 'I fixed 3 bugs', 1000],
    ['There are two failing tests in the login module.', 'There are 2 failing', 900],
    ['The build took 23 minutes on the new runner.', 'The build took twenty three minutes', 1200],
    ["J'ai corrigé 3 bugs dans le module.", "J'ai corrigé trois bugs", 900],
    ['Ich habe 3 Fehler im Modul behoben.', 'Ich habe drei Fehler', 900],
    ['Everything is fine now. I fixed 3 bugs in the module.', 'I fixed three bugs', 2300],
    [PR, 'checks are staging', 3000],
    ['I updated the Dockerfile and the image is smaller.', 'I updated the video', 1000],
    ['The build is green on every platform.', 'green on every flat', 1200],
    ['Yes, the tests pass. I also cleaned up the module.', 'Yes, yes.', 300],
    ['Yes, the tests pass. I also cleaned up the module.', 'Yes, okay.', 1300],
    ['Okay. I will rename the function in every file.', 'Okay. All right.', 300],
    ['Okay. I will rename the function in every file.', 'Okay, I go.', 300],
    ['No, the tests do not cover that case.', 'No. Okay.', 300],
    ['Right, the config was wrong in the staging file.', 'right to continue.', 600],
    ['Sure. I can split the pull request in two.', "I can't split the field right...", 1200],
    ['Merge conflicts are resolved. I kept your version of the file.', "you can't fix it.", 900],
    [PR, "done. We'll go over a quick.", 600],
    ['I committed the changes and merged main into your branch.', 'I can make a bit sure.', 300],
    ['The API returns 200 OK now.', 'The API returns two hundred okay', 1000],
    ['The pipeline is now green.', 'The pipeline is now now', 1000],
    ['The button is wider and brighter, and the label no longer wraps.', 'button is wider and right.', 750],
    ['He corregido dos errores en el módulo.', 'He corregido los errores', 900],
    ['I ran the tests and they all pass now. You can go ahead and merge.', 'you can go ahead.', 3000],
    ['I fixed the first one. I will continue with the other two files.', 'I will continue with.', 2000],
    ['The tests pass on every platform. Do you want me to open the pull request?', 'Do you want me to', 2600],
    ['I removed the cache from the pipeline.', 'I removed a cash', 1000],
    ['The build is green. I pushed the fix.', 'The build is green. The build is green.', 1200],
    ["J'ai corrigé le bug dans le module.", "J'ai corrigé un bogue. Merci.", 1000],
    ['He corregido el error en el módulo.', 'He corregido el error. ¡Gracias por ver el vídeo!', 1200],
    [PR, 'The pull request. Thank you.', 1000],
    [PR, 'Done the pull request. Thanks for watching!', 1000],
    ['I created the worktree and started the agent.', 'I created the work tree', 1100],
    ['I opened the work tree and started the agent.', 'I opened the worktree', 1100],
    ['Everything works. The TypeScript build is green.', 'Everything works. The type script', 1300],
    ['I ran the ESLint checks and they pass.', 'I ran the ES lint checks', 1100],
    ['I set up the VM and the runner.', 'I set up the V M', 1100],
    ["The tests don't pass on Windows.", 'The tests do not pass', 1000],
    ['Coverage is at 85% now, one point more.', 'Coverage is at 85 percent', 1100],
    ['I updated echo.ts and the tests pass.', 'I updated echo dot ts', 1100],
    ['I fixed src/app.ts and pushed.', 'I fixed src slash app', 1100],
    ['I will now write the tests.', 'I will now right the tests', 1000],
    [PR, 'The pull request [BLANK_AUDIO]', 1000],
    [PR, 'The pull request (upbeat music)', 1000],
    ['La branche est à jour. Je lance les tests.', "La branche est à jour. Merci d'avoir regardé cette vidéo.", 1200],
    ['La branche est à jour. Je lance les tests.', "La branche est à jour. Sous-titrage ST' 501", 1200],
  ])('holds the echo of %j heard as %j', (reply, heard, at) => {
    for (const after of [100, 300]) expect(hear(reply, heard, { at, after }).ignored).toBe(heard);
  });

  it('judges a recognizer stuck on one word at once', () => {
    const t0 = performance.now();
    for (const w of [' bye', ' thank you.', '!']) hear(PR, `The pull request${w.repeat(300)} now`, { at: 1000, after: 300 });
    expect(performance.now() - t0).toBeLessThan(1000);
  });

  it('judges a sound against the reply it was heard over, even once another one plays', () => {
    const g = new EchoGuard(() => t);
    t = 1000;
    g.begin(LOGIN);
    t = 1400;
    g.end();
    const over = JSON.parse(JSON.stringify(g.over({ from: 1100, after: 100 })));
    t = 90_000;
    g.begin(PR);
    expect(EchoGuard.judge(over, 'I edit.')).toEqual({ text: '', ignored: 'I edit.' });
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
