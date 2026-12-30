import { describe, expect, it } from 'vitest';
import { INITIAL, isFiller, micOpen, step, type Effect, type TurnEvent, type TurnState } from './turn';

function run(events: TurnEvent[], from: TurnState = INITIAL): { state: TurnState; effects: Effect[][] } {
  let state = from;
  const effects: Effect[][] = [];
  for (const e of events) {
    const r = step(state, e);
    state = r.state;
    effects.push(r.effects);
  }
  return { state, effects };
}

const kinds = (e: Effect[]) => e.map((x) => x.kind);
const on = (...more: TurnEvent[]) => run([{ type: 'enable' }, ...more]);

describe('turn state machine', () => {
  it('opens the microphone when enabled and closes it when disabled', () => {
    const r = on({ type: 'disable' });
    expect(kinds(r.effects[0])).toEqual(['openMic']);
    expect(kinds(r.effects[1])).toEqual(['stopSpeech', 'stopWaiting', 'closeMic']);
    expect(r.state).toEqual(INITIAL);
  });

  it('ignores a second enable and a disable while off', () => {
    expect(on({ type: 'enable' }).effects[1]).toEqual([]);
    expect(run([{ type: 'disable' }]).effects[0]).toEqual([]);
  });

  it('takes a full turn: hear, transcribe, send, wait, speak, listen', () => {
    const r = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'transcript', to: 'l1', text: ' fix the bug ' }, { type: 'reply', text: 'Done.' }, { type: 'speakEnd' });
    expect(kinds(r.effects[1])).toEqual(['startCapture']);
    expect(kinds(r.effects[2])).toEqual(['finishCapture']);
    expect(r.effects[3]).toEqual([{ kind: 'send', to: 'l1', text: 'fix the bug' }]);
    expect(r.effects[4]).toEqual([{ kind: 'speak', text: 'Done.' }]);
    expect(r.state.phase).toBe('listening');
  });

  it('lets the user barge in over the spoken reply', () => {
    const r = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'transcript', to: 'l1', text: 'hello' }, { type: 'reply', text: 'Hi' }, { type: 'speechStart' });
    expect(kinds(r.effects[5])).toEqual(['stopSpeech', 'startCapture']);
    expect(r.state.phase).toBe('hearing');
  });

  it('ignores speech while the microphone is not live', () => {
    const r = on({ type: 'mute' }, { type: 'speechStart' });
    expect(r.effects[2]).toEqual([]);
    expect(r.state.phase).toBe('listening');
  });

  it('mutes instantly: stops speech, closes the microphone and puts the half sentence in the message box', () => {
    const r = on({ type: 'speechStart' }, { type: 'mute' }, { type: 'transcript', to: 'l1', text: 'fix the', draft: true });
    expect(r.effects[2]).toEqual([{ kind: 'stopSpeech' }, { kind: 'finishCapture', draft: true }, { kind: 'closeMic' }]);
    expect(r.effects[3]).toEqual([{ kind: 'draft', to: 'l1', text: 'fix the' }]);
    expect(r.state).toMatchObject({ phase: 'listening', muted: true, pending: 0 });
    expect(micOpen(r.state)).toBe(false);
  });

  it('still sends a sentence that was finished before muting', () => {
    const r = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'mute' }, { type: 'transcript', to: 'l1', text: 'fix it' });
    expect(r.effects[4]).toEqual([{ kind: 'send', to: 'l1', text: 'fix it' }]);
  });

  it('mutes while speaking and waiting without getting stuck', () => {
    const speaking = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'transcript', to: 'l1', text: 'go' }, { type: 'reply', text: 'ok' }, { type: 'mute' });
    expect(speaking.state.phase).toBe('listening');
    const waiting = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'transcript', to: 'l1', text: 'go' }, { type: 'mute' });
    expect(waiting.state.phase).toBe('waiting');
  });

  it.each([
    ['muted', { type: 'mute' }, { type: 'unmute' }],
    ['hidden', { type: 'suspend' }, { type: 'resume' }],
  ] as [string, TurnEvent, TurnEvent][])('reads a reply that arrives while %s as soon as that ends', (_n, away, back) => {
    const r = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'transcript', to: 'l1', text: 'go' }, away, { type: 'reply', text: 'ok' }, back);
    expect(r.effects[5]).toEqual([]);
    expect(r.effects[6]).toEqual([{ kind: 'openMic' }, { kind: 'speak', text: 'ok' }]);
    expect(r.state.phase).toBe('speaking');
  });

  it('reopens the microphone on unmute', () => {
    const r = on({ type: 'mute' }, { type: 'unmute' });
    expect(kinds(r.effects[2])).toEqual(['openMic']);
    expect(micOpen(r.state)).toBe(true);
  });

  it('pauses when hidden and resumes when visible, unless muted', () => {
    const r = on({ type: 'suspend' }, { type: 'resume' });
    expect(kinds(r.effects[1])).toEqual(['closeMic']);
    expect(kinds(r.effects[2])).toEqual(['openMic']);
    const m = on({ type: 'mute' }, { type: 'suspend' }, { type: 'resume' });
    expect(m.effects[2]).toEqual([]);
    expect(m.effects[3]).toEqual([]);
  });

  it('enables suspended without opening the microphone', () => {
    const r = run([{ type: 'suspend' }, { type: 'enable' }, { type: 'resume' }]);
    expect(r.effects[1]).toEqual([]);
    expect(kinds(r.effects[2])).toEqual(['openMic']);
  });

  it('sends what was being said when the app is hidden', () => {
    const r = on({ type: 'speechStart' }, { type: 'suspend' }, { type: 'transcript', to: 'l1', text: 'run it' });
    expect(r.effects[2]).toEqual([{ kind: 'finishCapture' }, { kind: 'closeMic' }]);
    expect(r.effects[3]).toEqual([{ kind: 'send', to: 'l1', text: 'run it' }]);
  });

  it('keeps the last words when voice is stopped or the microphone is lost, in the message box', () => {
    for (const end of [{ type: 'disable' }, { type: 'micFailed', error: 'mic-lost' }] as TurnEvent[]) {
      const r = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'speechStart' }, end, { type: 'transcript', to: 'l1', text: 'one' }, { type: 'transcript', to: 'l1', text: 'two', draft: true });
      expect(r.effects[4]).toContainEqual({ kind: 'finishCapture', draft: true });
      expect([...r.effects[5], ...r.effects[6]]).toEqual([
        { kind: 'draft', to: 'l1', text: 'one' },
        { kind: 'draft', to: 'l1', text: 'two' },
      ]);
      expect(r.state).toMatchObject({ phase: 'off', pending: 0, carry: null });
    }
  });

  it('goes back to listening on empty or filler transcripts', () => {
    for (const text of ['', '  ', 'um', 'Uh, hmm...']) {
      const r = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'transcript', to: 'l1', text });
      expect(r.effects[3]).toEqual([]);
      expect(r.state.phase).toBe('listening');
    }
    expect(isFiller('um fix it')).toBe(false);
    expect(isFiller('uh'.repeat(50000) + '!')).toBe(false);
    expect(isFiller(' um, uh... hmm ')).toBe(true);
  });

  it('goes back to listening when the capture was too short', () => {
    expect(on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'noSpeech' }).state.phase).toBe('listening');
    expect(on({ type: 'noSpeech' }).state.phase).toBe('listening');
  });

  it('joins a turn spoken while the previous one was still transcribing', () => {
    const r = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'speechStart' }, { type: 'transcript', to: 'l1', text: 'first part' }, { type: 'speechEnd' }, { type: 'transcript', to: 'l1', text: 'second part' });
    expect(r.state.carry).toBeNull();
    expect(r.effects[6]).toEqual([{ kind: 'send', to: 'l1', text: 'first part second part' }]);
  });

  it('does not send a carry-only filler turn twice', () => {
    const r = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'speechStart' }, { type: 'transcript', to: 'l1', text: 'real words' }, { type: 'speechEnd' }, { type: 'transcript', to: 'l1', text: 'um' });
    expect(r.effects[6]).toEqual([{ kind: 'send', to: 'l1', text: 'real words' }]);
  });

  it('shows the error and keeps listening when the transcription server is offline', () => {
    const r = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'sttFailed', error: 'stt-offline' });
    expect(r.state).toMatchObject({ phase: 'listening', error: 'stt-offline' });
  });

  it('turns voice off when no speech recognition exists', () => {
    const r = on({ type: 'speechStart' }, { type: 'sttFailed', error: 'stt-unsupported' });
    expect(kinds(r.effects[2])).toEqual(['stopSpeech', 'stopWaiting', 'finishCapture', 'closeMic']);
    expect(r.state).toMatchObject({ phase: 'off', error: 'stt-unsupported' });
  });

  it('keeps hearing when a stale transcription fails mid-turn', () => {
    const r = on({ type: 'speechStart' }, { type: 'sttFailed', error: 'stt-offline' });
    expect(r.state.phase).toBe('hearing');
  });

  it('turns voice off with the reason when the microphone is denied, unavailable or lost', () => {
    for (const error of ['mic-denied', 'mic-unavailable', 'mic-lost'] as const) {
      const r = on({ type: 'micFailed', error });
      expect(r.state).toMatchObject({ phase: 'off', error });
      expect(kinds(r.effects[1])).toContain('closeMic');
    }
    expect(run([{ type: 'micFailed', error: 'mic-lost' }]).state).toEqual(INITIAL);
  });

  it('reports a failed send and keeps listening', () => {
    const r = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'transcript', to: 'l1', text: 'go' }, { type: 'sendFailed' });
    expect(r.state).toMatchObject({ phase: 'listening', error: 'send-failed' });
    const none = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'transcript', to: 'l1', text: 'go' }, { type: 'sendFailed', reason: 'no-session' });
    expect(none.state.error).toBe('no-session');
    
  });

  it('clears the error on dismiss and when the next turn goes through', () => {
    const r = on({ type: 'sttFailed', error: 'stt-offline' }, { type: 'dismissError' });
    expect(r.state.error).toBeNull();
    const next = on({ type: 'sttFailed', error: 'stt-offline' }, { type: 'speechStart' }, { type: 'speechEnd' }, { type: 'transcript', to: 'l1', text: 'go' });
    expect(next.state.error).toBeNull();
  });

  it('reads a reply that arrives while the user talks once the user is done', () => {
    const r = on({ type: 'speechStart' }, { type: 'reply', text: 'late' }, { type: 'speechEnd' }, { type: 'transcript', to: 'l1', text: 'and this' });
    expect(r.effects[2]).toEqual([]);
    expect(r.effects[4]).toEqual([
      { kind: 'send', to: 'l1', text: 'and this' },
      { kind: 'speak', text: 'late' },
    ]);
    expect(r.state.awaiting).toBe(1);
    expect(step(r.state, { type: 'speakEnd' }).state.phase).toBe('waiting');
  });

  it('reads several replies one after the other', () => {
    const r = on({ type: 'reply', text: 'one' }, { type: 'reply', text: 'two' }, { type: 'speakEnd' }, { type: 'speakEnd' });
    expect(r.effects[2]).toEqual([]);
    expect(r.effects[3]).toEqual([{ kind: 'speak', text: 'two' }]);
    expect(r.state.phase).toBe('listening');
  });

  it('goes back to listening on an empty reply and ignores one while off', () => {
    const empty = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'transcript', to: 'l1', text: 'go' }, { type: 'reply', text: ' ' });
    expect(empty.state.phase).toBe('listening');
    expect(run([{ type: 'reply', text: 'x' }]).effects[0]).toEqual([]);
  });

  it('keeps waiting after reading what the agent asks', () => {
    const r = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'transcript', to: 'l1', text: 'go' }, { type: 'reply', text: 'May I?', more: true }, { type: 'speakEnd' });
    expect(r.effects[4]).toEqual([{ kind: 'speak', text: 'May I?' }]);
    expect(r.state.phase).toBe('waiting');
  });

  it('sends each sentence to the session it was spoken in', () => {
    const r = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'speechStart' }, { type: 'transcript', to: 'l1', text: 'for one' }, { type: 'speechEnd' }, { type: 'transcript', to: 'l2', text: 'for two' });
    expect(r.effects[6]).toEqual([
      { kind: 'send', to: 'l1', text: 'for one' },
      { kind: 'send', to: 'l2', text: 'for two' },
    ]);
  });

  it('goes on hearing over a split and sends the parts as one message', () => {
    const r = on({ type: 'speechStart' }, { type: 'speechSplit' }, { type: 'transcript', to: 'l1', text: 'part one' }, { type: 'speechEnd' }, { type: 'transcript', to: 'l1', text: 'part two' });
    expect(r.effects[2]).toEqual([{ kind: 'finishCapture' }, { kind: 'startCapture', more: true }]);
    expect(r.effects[3]).toEqual([]);
    expect(r.effects[5]).toEqual([{ kind: 'send', to: 'l1', text: 'part one part two' }]);
    expect(on({ type: 'speechSplit' }).effects[1]).toEqual([]);
  });

  it('shows what it took for the reply and sends it when asked', () => {
    const r = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'ignored', to: 'l1', text: 'Postgres' }, { type: 'sendIgnored' });
    expect(r.effects[3]).toEqual([]);
    expect(run([{ type: 'enable' }, { type: 'speechStart' }, { type: 'speechEnd' }, { type: 'ignored', to: 'l1', text: 'Postgres' }]).state).toMatchObject({ phase: 'listening', ignored: { to: 'l1', text: 'Postgres' } });
    expect(r.effects[4]).toEqual([{ kind: 'send', to: 'l1', text: 'Postgres' }]);
    expect(r.state.ignored).toBeNull();
    expect(on({ type: 'sendIgnored' }).effects[1]).toEqual([]);
  });

  it('never drops what it took for the reply: the next words, a stop or a mute then stop put it in the message box', () => {
    const base = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'ignored', to: 'l1', text: 'Go left' }).state;
    const drafted = { kind: 'draft', to: 'l1', text: 'Go left', echo: true };
    expect(run([{ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'transcript', to: 'l1', text: 'now' }], base).effects[2]).toEqual([drafted, { kind: 'send', to: 'l1', text: 'now' }]);
    expect(run([{ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'ignored', to: 'l1', text: 'other' }], base).effects[2]).toEqual([drafted]);
    expect(run([{ type: 'disable' }], base).effects[0]).toContainEqual(drafted);
    expect(run([{ type: 'mute' }, { type: 'disable' }], base).effects[1]).toContainEqual(drafted);
    expect(run([{ type: 'micFailed', error: 'mic-lost' }], base).effects[0]).toContainEqual(drafted);
    expect(on({ type: 'speechStart' }, { type: 'disable' }, { type: 'ignored', to: 'l1', text: 'Go left' }).effects[3]).toEqual([drafted]);
    expect(run([{ type: 'dismissError' }, { type: 'disable' }], base).effects[1]).not.toContainEqual(drafted);
    expect(on({ type: 'ignored', to: 'l1', text: 'Thank you.' }, { type: 'disable' }).effects[2].map((e) => e.kind)).not.toContain('draft');
  });

  it('shows the words taken for the reply again once an error is dismissed', () => {
    const s = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'ignored', to: 'l1', text: 'Go left' }, { type: 'sendFailed' }).state;
    expect(step(s, { type: 'dismissError' }).state).toMatchObject({ error: null, ignored: { text: 'Go left' } });
  });

  it('sends kept words on Retry with voice off, but not a filler', () => {
    expect(run([{ type: 'recovered', to: 'l1', text: 'go', send: true }]).effects[0]).toEqual([{ kind: 'send', to: 'l1', text: 'go' }]);
    expect(run([{ type: 'recovered', to: 'l1', text: 'um', send: true }]).effects[0]).toEqual([]);
  });

  it('says why words are kept, not what happened to the microphone, once voice is back', () => {
    const r = on({ type: 'kept', n: 1 }, { type: 'unsent', error: 'not-sent' }, { type: 'micFailed', error: 'mic-lost' });
    expect(r.state).toMatchObject({ phase: 'off', error: 'mic-lost', kept: 1 });
    expect(step(r.state, { type: 'enable' }).state).toMatchObject({ phase: 'listening', error: 'not-sent', kept: 1 });
  });

  it('keeps the error and the retry until the kept words are sent or discarded', () => {
    const failed = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'kept', n: 1 }, { type: 'sttFailed', error: 'stt-offline' }).state;
    expect(failed).toMatchObject({ error: 'stt-offline', kept: 1 });
    const off = step(failed, { type: 'disable' }).state;
    expect(off).toMatchObject({ phase: 'off', error: 'stt-offline', kept: 1 });
    expect(step(off, { type: 'enable' }).state).toMatchObject({ phase: 'listening', error: 'stt-offline', kept: 1 });
    expect(run([{ type: 'retry' }], failed).state).toMatchObject({ phase: 'transcribing', error: null });
    expect(run([{ type: 'retry' }, { type: 'recovered', to: 'l1', text: 'go' }, { type: 'kept', n: 0 }, { type: 'noSpeech' }], failed).effects[3]).toEqual([{ kind: 'send', to: 'l1', text: 'go' }]);
    expect(step(failed, { type: 'kept', n: 0 }).state.error).toBeNull();
    expect(step(failed, { type: 'dismissError' })).toMatchObject({ state: { kept: 0, error: null }, effects: [{ kind: 'dropKept' }] });
    expect(on({ type: 'retry' }).state.phase).toBe('listening');
    expect(on({ type: 'unsent', error: 'no-session' }).state.error).toBe('no-session');
  });

  it('sends both parts when a second turn is spoken while the first is still being transcribed', () => {
    const r = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'speechStart' }, { type: 'speechEnd' }, { type: 'transcript', to: 'l1', text: 'refactor the parser' }, { type: 'transcript', to: 'l1', text: 'and add tests' });
    expect(r.effects[5]).toEqual([]);
    expect(r.effects[6]).toEqual([{ kind: 'send', to: 'l1', text: 'refactor the parser and add tests' }]);
    expect(r.state.pending).toBe(0);
  });

  it('does not lose the real transcript when a cough resolves first', () => {
    const r = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'speechStart' }, { type: 'speechEnd' }, { type: 'transcript', to: 'l1', text: '' }, { type: 'transcript', to: 'l1', text: 'run the tests' });
    expect(r.effects[6]).toEqual([{ kind: 'send', to: 'l1', text: 'run the tests' }]);
  });

  it('keeps transcribing when hidden mid-turn while an earlier capture is still pending', () => {
    const r = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'speechStart' }, { type: 'suspend' });
    expect(r.state.phase).toBe('transcribing');
  });

  it('ignores stray events in the wrong phase', () => {
    expect(on({ type: 'speakEnd' }).state.phase).toBe('listening');
    expect(on({ type: 'speechEnd' }).state.phase).toBe('listening');
    expect(run([{ type: 'transcript', to: 'l1', text: 'um' }]).state).toEqual(INITIAL);
    expect(run([{ type: 'unmute' }, { type: 'mute' }, { type: 'resume' }]).state).toEqual(INITIAL);
    expect(run([{ type: 'speechStart' }]).state).toEqual(INITIAL);
    expect(on({ type: 'mute' }, { type: 'mute' }).effects[2]).toEqual([]);
    expect(on({ type: 'unmute' }).effects[1]).toEqual([]);
    expect(on({ type: 'dismissError' }).effects[1]).toEqual([]);
  });
});
