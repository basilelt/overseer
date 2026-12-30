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
    expect(kinds(r.effects[1])).toEqual(['stopSpeech', 'cancelStt', 'closeMic']);
    expect(r.state).toEqual(INITIAL);
  });

  it('ignores a second enable and a disable while off', () => {
    expect(on({ type: 'enable' }).effects[1]).toEqual([]);
    expect(run([{ type: 'disable' }]).effects[0]).toEqual([]);
  });

  it('takes a full turn: hear, transcribe, send, wait, speak, listen', () => {
    const r = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'transcript', text: ' fix the bug ' }, { type: 'reply', text: 'Done.' }, { type: 'speakEnd' });
    expect(kinds(r.effects[1])).toEqual(['startCapture']);
    expect(kinds(r.effects[2])).toEqual(['finishCapture']);
    expect(r.effects[3]).toEqual([{ kind: 'send', text: 'fix the bug' }]);
    expect(r.effects[4]).toEqual([{ kind: 'speak', text: 'Done.' }]);
    expect(r.state.phase).toBe('listening');
  });

  it('lets the user barge in over the spoken reply', () => {
    const r = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'transcript', text: 'hello' }, { type: 'reply', text: 'Hi' }, { type: 'speechStart' });
    expect(kinds(r.effects[5])).toEqual(['stopSpeech', 'startCapture']);
    expect(r.state.phase).toBe('hearing');
  });

  it('ignores speech while the microphone is not live', () => {
    const r = on({ type: 'mute' }, { type: 'speechStart' });
    expect(r.effects[2]).toEqual([]);
    expect(r.state.phase).toBe('listening');
  });

  it('mutes instantly: stops speech, drops the turn and closes the microphone', () => {
    const r = on({ type: 'speechStart' }, { type: 'mute' });
    expect(kinds(r.effects[2])).toEqual(['stopSpeech', 'cancelStt', 'discardCapture', 'closeMic']);
    expect(r.state).toMatchObject({ phase: 'listening', muted: true });
    expect(micOpen(r.state)).toBe(false);
  });

  it('mutes while speaking and waiting without getting stuck', () => {
    const speaking = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'transcript', text: 'go' }, { type: 'reply', text: 'ok' }, { type: 'mute' });
    expect(speaking.state.phase).toBe('listening');
    const waiting = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'transcript', text: 'go' }, { type: 'mute' });
    expect(waiting.state.phase).toBe('listening');
  });

  it('does not speak a reply that arrives while muted', () => {
    const r = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'transcript', text: 'go' }, { type: 'mute' }, { type: 'reply', text: 'ok' });
    expect(r.effects[5]).toEqual([]);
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

  it('drops a half-heard turn when the app is hidden', () => {
    const r = on({ type: 'speechStart' }, { type: 'suspend' });
    expect(kinds(r.effects[2])).toEqual(['discardCapture', 'closeMic']);
    expect(r.state.phase).toBe('listening');
  });

  it('goes back to listening on empty or filler transcripts', () => {
    for (const text of ['', '  ', 'um', 'Uh, hmm...']) {
      const r = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'transcript', text });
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
    const r = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'speechStart' }, { type: 'transcript', text: 'first part' }, { type: 'speechEnd' }, { type: 'transcript', text: 'second part' });
    expect(r.state.carry).toBe('');
    expect(r.effects[6]).toEqual([{ kind: 'send', text: 'first part second part' }]);
  });

  it('does not send a carry-only filler turn twice', () => {
    const r = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'speechStart' }, { type: 'transcript', text: 'real words' }, { type: 'speechEnd' }, { type: 'transcript', text: 'um' });
    expect(r.effects[6]).toEqual([{ kind: 'send', text: 'real words' }]);
  });

  it('shows the error and keeps listening when the transcription server is offline', () => {
    const r = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'sttFailed', error: 'stt-offline' });
    expect(r.state).toMatchObject({ phase: 'listening', error: 'stt-offline' });
  });

  it('turns voice off when no speech recognition exists', () => {
    const r = on({ type: 'speechStart' }, { type: 'sttFailed', error: 'stt-unsupported' });
    expect(kinds(r.effects[2])).toEqual(['stopSpeech', 'cancelStt', 'discardCapture', 'closeMic']);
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
    const r = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'transcript', text: 'go' }, { type: 'sendFailed' });
    expect(r.state).toMatchObject({ phase: 'listening', error: 'send-failed' });
    const none = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'transcript', text: 'go' }, { type: 'sendFailed', reason: 'no-session' });
    expect(none.state.error).toBe('no-session');
    expect(on({ type: 'sendFailed' }).state.error).toBeNull();
  });

  it('clears the error on dismiss and when the next turn goes through', () => {
    const r = on({ type: 'sttFailed', error: 'stt-offline' }, { type: 'dismissError' });
    expect(r.state.error).toBeNull();
    const next = on({ type: 'sttFailed', error: 'stt-offline' }, { type: 'speechStart' }, { type: 'speechEnd' }, { type: 'transcript', text: 'go' });
    expect(next.state.error).toBeNull();
  });

  it('drops replies that arrive while the user is talking, and empty ones', () => {
    const talking = on({ type: 'speechStart' }, { type: 'reply', text: 'late' });
    expect(talking.effects[2]).toEqual([]);
    const empty = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'transcript', text: 'go' }, { type: 'reply', text: ' ' });
    expect(empty.state.phase).toBe('listening');
    expect(on({ type: 'reply', text: 'x' }).state.phase).toBe('speaking');
    expect(run([{ type: 'reply', text: 'x' }]).effects[0]).toEqual([]);
  });

  it('sends both parts when a second turn is spoken while the first is still being transcribed', () => {
    const r = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'speechStart' }, { type: 'speechEnd' }, { type: 'transcript', text: 'refactor the parser' }, { type: 'transcript', text: 'and add tests' });
    expect(r.effects[5]).toEqual([]);
    expect(r.effects[6]).toEqual([{ kind: 'send', text: 'refactor the parser and add tests' }]);
    expect(r.state.pending).toBe(0);
  });

  it('does not lose the real transcript when a cough resolves first', () => {
    const r = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'speechStart' }, { type: 'speechEnd' }, { type: 'transcript', text: '' }, { type: 'transcript', text: 'run the tests' });
    expect(r.effects[6]).toEqual([{ kind: 'send', text: 'run the tests' }]);
  });

  it('does not speak a reply while the app is hidden', () => {
    const r = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'transcript', text: 'go' }, { type: 'suspend' }, { type: 'reply', text: 'ok' });
    expect(r.effects[5]).toEqual([]);
    expect(r.state.phase).toBe('listening');
  });

  it('keeps transcribing when hidden mid-turn while an earlier capture is still pending', () => {
    const r = on({ type: 'speechStart' }, { type: 'speechEnd' }, { type: 'speechStart' }, { type: 'suspend' });
    expect(r.state.phase).toBe('transcribing');
  });

  it('ignores stray events in the wrong phase', () => {
    expect(on({ type: 'speakEnd' }).state.phase).toBe('listening');
    expect(on({ type: 'speechEnd' }).state.phase).toBe('listening');
    expect(on({ type: 'transcript', text: 'x' }).effects[1]).toEqual([]);
    expect(run([{ type: 'transcript', text: 'x' }]).state).toEqual(INITIAL);
    expect(run([{ type: 'unmute' }, { type: 'mute' }, { type: 'resume' }]).state).toEqual(INITIAL);
    expect(run([{ type: 'speechStart' }]).state).toEqual(INITIAL);
    expect(on({ type: 'mute' }, { type: 'mute' }).effects[2]).toEqual([]);
    expect(on({ type: 'unmute' }).effects[1]).toEqual([]);
    expect(on({ type: 'dismissError' }).effects[1]).toEqual([]);
    expect(run([{ type: 'sttFailed', error: 'stt-offline' }]).state).toEqual(INITIAL);
  });
});
