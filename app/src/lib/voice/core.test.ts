import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { MAX_TURN_MS, MIN_UTTERANCE_MS, NoSession, speakBudgetMs, STT_TIMEOUT_MS } from './core';
import { QUIET, rig, SPEECH } from './mock-rig';
import { SttError } from './stt';

const settle = () => vi.advanceTimersByTimeAsync(0);

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

describe('VoiceSession', () => {
  it('runs a full conversational turn from speech to a spoken reply', async () => {
    const r = rig();
    await r.start();
    expect(r.v.state.phase).toBe('listening');
    await r.say();
    await settle();
    await settle();
    expect(r.mic.startCapture).toHaveBeenCalledTimes(1);
    expect(r.deps.send).toHaveBeenCalledWith('fix the bug');
    expect(r.deps.reply).toHaveBeenCalled();
    await settle();
    expect(r.v.state.phase).toBe('speaking');
    expect(r.speaker.speak).toHaveBeenCalledWith('All done.', 'en', 1, expect.any(Function), expect.any(Function));
    r.endSpeech();
    expect(r.v.state.phase).toBe('listening');
  });

  it('keeps speaking over its own echo when the speech engine starts late and says so', async () => {
    const r = rig();
    await r.start();
    r.frames(0.003, 500);
    await r.say();
    await settle();
    await settle();
    expect(r.v.state.phase).toBe('speaking');
    r.frames(0.003, 3000);
    r.startSpeech();
    r.frames(0.06, 800);
    expect(r.v.state.phase).toBe('speaking');
  });

  it('takes the same late playback for the user when the engine never announced its start', async () => {
    const r = rig();
    await r.start();
    r.frames(0.003, 500);
    await r.say();
    await settle();
    await settle();
    expect(r.v.state.phase).toBe('speaking');
    r.frames(0.003, 3000);
    r.frames(0.06, 800);
    expect(r.v.state.phase).not.toBe('speaking');
  });

  it('lets the user interrupt the spoken reply', async () => {
    const r = rig();
    await r.start();
    await r.say();
    await settle();
    await settle();
    expect(r.v.state.phase).toBe('speaking');
    r.frames(QUIET, 2000);
    r.frames(SPEECH, 200);
    expect(r.v.state.phase).toBe('speaking');
    r.frames(SPEECH, 400);
    expect(r.speaker.stop).toHaveBeenCalled();
    expect(r.v.state.phase).toBe('hearing');
    expect(r.mic.startCapture).toHaveBeenCalledTimes(2);
  });

  it('does not hear its own playback as the user, but still yields to a louder voice', async () => {
    const r = rig();
    await r.start();
    await r.say();
    await settle();
    await settle();
    expect(r.v.state.phase).toBe('speaking');
    for (let i = 0; i < 1500; i++) r.frames(0.03 + 0.04 * Math.abs(Math.sin(i / 7)), 20);
    expect(r.v.state.phase).toBe('speaking');
    expect(r.speaker.stop).not.toHaveBeenCalled();
    r.frames(0.4, 400);
    expect(r.v.state.phase).toBe('hearing');
  });

  it('drops the early recognition when the reply starts being spoken', async () => {
    const r = rig();
    await r.start();
    await r.say();
    r.frames(SPEECH, 40);
    await settle();
    await settle();
    await settle();
    r.frames(QUIET, 2000);
    expect(r.sess.cancel).toHaveBeenCalled();
  });

  it('does not read the reply aloud when speaking is off', async () => {
    const r = rig();
    r.cfg.speak = false;
    await r.start();
    await r.say();
    await settle();
    await settle();
    await settle();
    expect(r.speaker.speak).not.toHaveBeenCalled();
    expect(r.v.state.phase).toBe('listening');
  });

  it('drops a click shorter than the minimum utterance without calling the recognizer', async () => {
    const r = rig({ pcmMs: MIN_UTTERANCE_MS - 50 });
    await r.start();
    await r.say();
    await settle();
    expect(r.sess.finish).not.toHaveBeenCalled();
    expect(r.sess.cancel).toHaveBeenCalled();
    expect(r.deps.send).not.toHaveBeenCalled();
    expect(r.v.state.phase).toBe('listening');
  });

  it('ignores filler transcripts', async () => {
    const r = rig({ text: 'um' });
    await r.start();
    await r.say();
    await settle();
    await settle();
    expect(r.deps.send).not.toHaveBeenCalled();
    expect(r.v.state.phase).toBe('listening');
  });

  it('mutes instantly: discards the turn, closes the microphone, sends nothing', async () => {
    const r = rig();
    await r.start();
    r.frames(SPEECH, 400);
    expect(r.v.state.phase).toBe('hearing');
    r.v.dispatch({ type: 'mute' });
    expect(r.mic.discardCapture).toHaveBeenCalled();
    expect(r.mic.close).toHaveBeenCalled();
    await settle();
    expect(r.deps.send).not.toHaveBeenCalled();
    r.v.dispatch({ type: 'unmute' });
    await settle();
    expect(r.deps.open).toHaveBeenCalledTimes(2);
  });

  it('drops a transcript that comes back after muting', async () => {
    let resolve: (t: string) => void = () => {};
    const r = rig();
    r.sess.finish.mockImplementation(() => new Promise<string>((res) => (resolve = res)));
    await r.start();
    await r.say();
    await settle();
    r.v.dispatch({ type: 'mute' });
    resolve('late words');
    await settle();
    expect(r.deps.send).not.toHaveBeenCalled();
  });

  it('closes the microphone when hidden and reopens it when visible', async () => {
    const r = rig();
    await r.start();
    r.v.dispatch({ type: 'suspend' });
    expect(r.mic.close).toHaveBeenCalled();
    r.v.dispatch({ type: 'resume' });
    await settle();
    expect(r.deps.open).toHaveBeenCalledTimes(2);
  });

  it('closes a microphone that finished opening after it was turned off', async () => {
    const r = rig();
    r.v.dispatch({ type: 'enable' });
    r.v.dispatch({ type: 'disable' });
    await settle();
    expect(r.mic.close).toHaveBeenCalled();
    expect(r.v.state.phase).toBe('off');
  });

  it('reports a denied or missing microphone and stays off', async () => {
    const denied = rig({ open: vi.fn(async () => Promise.reject(Object.assign(new Error('x'), { code: 'mic-denied' }))) });
    denied.v.dispatch({ type: 'enable' });
    await settle();
    expect(denied.v.state).toMatchObject({ phase: 'off', error: 'mic-denied' });
    const gone = rig({ open: vi.fn(async () => Promise.reject(new Error('boom'))) });
    gone.v.dispatch({ type: 'enable' });
    await settle();
    expect(gone.v.state.error).toBe('mic-unavailable');
  });

  it('ignores a stale open failure after disable', async () => {
    const r = rig({ open: vi.fn(async () => Promise.reject(new Error('late'))) });
    r.v.dispatch({ type: 'enable' });
    r.v.dispatch({ type: 'disable' });
    await settle();
    expect(r.v.state.error).toBeNull();
  });

  it('turns voice off when the microphone is unplugged', async () => {
    const r = rig();
    await r.start();
    r.handlers().onLost();
    expect(r.v.state).toMatchObject({ phase: 'off', error: 'mic-lost' });
  });

  it('turns voice off when no recognizer is available', async () => {
    const r = rig({ stt: () => null });
    await r.start();
    r.frames(SPEECH, 400);
    expect(r.v.state).toMatchObject({ phase: 'off', error: 'stt-unsupported' });
  });

  it('keeps listening and flags the error when the server is offline or times out', async () => {
    const r = rig();
    r.sess.finish.mockRejectedValue(new SttError('stt-offline', 'down'));
    await r.start();
    await r.say();
    await settle();
    await settle();
    expect(r.v.state).toMatchObject({ phase: 'listening', error: 'stt-offline' });
    const slow = rig();
    slow.sess.finish.mockImplementation(() => new Promise(() => {}));
    await slow.start();
    await slow.say();
    await vi.advanceTimersByTimeAsync(STT_TIMEOUT_MS + 10);
    expect(slow.v.state.phase).toBe('listening');
    expect(slow.deps.send).not.toHaveBeenCalled();
    const unsupported = rig();
    unsupported.sess.finish.mockRejectedValue(new SttError('stt-unsupported', 'no'));
    await unsupported.start();
    await unsupported.say();
    await settle();
    await settle();
    expect(unsupported.v.state).toMatchObject({ phase: 'off', error: 'stt-unsupported' });
  });

  it('reports no session and failed sends without losing the conversation', async () => {
    const none = rig({ send: vi.fn(async () => Promise.reject(new NoSession('none'))) });
    await none.start();
    await none.say();
    await settle();
    await settle();
    expect(none.v.state).toMatchObject({ phase: 'listening', error: 'no-session' });
    const bad = rig({ send: vi.fn(async () => Promise.reject(new Error('refused'))) });
    await bad.start();
    await bad.say();
    await settle();
    await settle();
    expect(bad.v.state).toMatchObject({ phase: 'listening', error: 'send-failed' });
  });

  it('aborts the wait for a reply when stopped', async () => {
    let signal!: AbortSignal;
    const r = rig({ reply: vi.fn((_t, s: AbortSignal) => ((signal = s), new Promise<string>(() => {}))) });
    await r.start();
    await r.say();
    await settle();
    await settle();
    expect(r.v.state.phase).toBe('waiting');
    r.v.dispatch({ type: 'disable' });
    expect(signal.aborted).toBe(true);
    expect(r.speaker.stop).toHaveBeenCalled();
  });

  it('ends a turn that never pauses at the maximum length', async () => {
    const r = rig();
    await r.start();
    r.frames(SPEECH, MAX_TURN_MS + 1000);
    expect(r.mic.stopCapture).toHaveBeenCalled();
  });

  it('does not wait for the speech engine when it is missing', async () => {
    const r = rig();
    r.speaker.supported = false;
    await r.start();
    await r.say();
    await settle();
    await settle();
    await settle();
    expect(r.speaker.speak).not.toHaveBeenCalled();
    expect(r.v.state.phase).toBe('listening');
  });

  it('stops waiting for a speech engine that never reports the end', async () => {
    const r = rig();
    await r.start();
    await r.say();
    await settle();
    await settle();
    await settle();
    expect(r.v.state.phase).toBe('speaking');
    await vi.advanceTimersByTimeAsync(speakBudgetMs('All done.') + 10);
    expect(r.speaker.stop).toHaveBeenCalled();
    expect(r.v.state.phase).toBe('listening');
  });

  it('publishes the final state when an effect raises another event', async () => {
    const r = rig({ stt: () => null });
    await r.start();
    r.frames(SPEECH, 400);
    expect(r.v.state.phase).toBe('off');
    expect(r.states.at(-1)?.phase).toBe('off');
    expect(r.states.at(-1)?.error).toBe('stt-unsupported');
  });

  it('does not stay on speaking when the reply has nothing to say', async () => {
    const r = rig({ reply: vi.fn(async () => '![](x.png)') });
    r.speaker.speak.mockImplementation((_t, _l, _r, end) => (end(), () => {}));
    await r.start();
    await r.say();
    await settle();
    await settle();
    await settle();
    expect(r.states.at(-1)?.phase).toBe('listening');
  });

  it('never sends a turn that hit the length cap and recalibrates', async () => {
    const r = rig();
    await r.start();
    r.frames(SPEECH, MAX_TURN_MS + 1000);
    await settle();
    await settle();
    expect(r.deps.send).not.toHaveBeenCalled();
  });

  it('reports the server as offline when recognition times out and cancels it', async () => {
    const r = rig();
    r.sess.finish.mockImplementation(() => new Promise(() => {}));
    await r.start();
    await r.say();
    await vi.advanceTimersByTimeAsync(STT_TIMEOUT_MS + 10);
    expect(r.sess.cancel).toHaveBeenCalled();
    expect(r.v.state).toMatchObject({ phase: 'listening', error: 'stt-offline' });
  });

  it('starts recognition at the first loud frames so the first word is not lost, and reuses it for the turn', async () => {
    const r = rig();
    await r.start();
    r.frames(SPEECH, 40);
    expect(r.stt.start).toHaveBeenCalledTimes(1);
    r.frames(SPEECH, 360);
    expect(r.stt.start).toHaveBeenCalledTimes(1);
    expect(r.mic.startCapture).toHaveBeenCalledTimes(1);
  });

  it('cancels the early recognition when the burst was only noise', async () => {
    const r = rig();
    await r.start();
    r.frames(SPEECH, 40);
    r.frames(QUIET, 100);
    expect(r.sess.cancel).toHaveBeenCalledTimes(1);
    expect(r.stt.start).toHaveBeenCalledTimes(1);
    expect(r.v.state.phase).toBe('listening');
  });

  it('does not start recognition early while the assistant is talking', async () => {
    const r = rig();
    await r.start();
    await r.say();
    await settle();
    await settle();
    await settle();
    expect(r.v.state.phase).toBe('speaking');
    const before = (r.stt.start as ReturnType<typeof vi.fn>).mock.calls.length;
    r.frames(SPEECH, 100);
    expect((r.stt.start as ReturnType<typeof vi.fn>).mock.calls.length).toBe(before);
  });

  it('publishes only real state changes', async () => {
    const r = rig();
    await r.start();
    const n = r.states.length;
    r.frames(QUIET, 5000);
    expect(r.states.length).toBe(n);
  });
});
