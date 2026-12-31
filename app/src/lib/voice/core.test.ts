import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { BACK_MS, BACK_OVER_REPLY_MS, MAX_KEPT_MS, MAX_TURN_MS, MIC_WAIT_MS, MIN_UTTERANCE_MS, NoSession, SEND_TIMEOUT_MS, speakBudgetMs, SPLIT_FROM_MS, SPLIT_MS, STT_TIMEOUT_MS, type Reply, type Ticket } from './core';
import { keptStore } from './kept-store';
import { mockIdb } from './mock-idb';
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
    expect(r.deps.send).toHaveBeenCalledWith('fix the bug', 'l1', expect.any(AbortSignal));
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
    expect(r.mic.startCapture).toHaveBeenLastCalledWith(BACK_OVER_REPLY_MS);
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

  it('mutes instantly and leaves the half sentence in the message box instead of sending it', async () => {
    const r = rig();
    await r.start();
    r.frames(SPEECH, 400);
    expect(r.v.state.phase).toBe('hearing');
    r.v.dispatch({ type: 'mute' });
    expect(r.mic.stopCapture).toHaveBeenCalled();
    expect(r.mic.close).toHaveBeenCalled();
    await settle();
    expect(r.deps.send).not.toHaveBeenCalled();
    expect(r.deps.draft).toHaveBeenCalledWith('fix the bug', 'l1', true);
    r.v.dispatch({ type: 'unmute' });
    await settle();
    expect(r.deps.open).toHaveBeenCalledTimes(2);
  });

  it('still sends a finished sentence whose transcript comes back after muting', async () => {
    let resolve: (t: string) => void = () => {};
    const r = rig();
    r.sess.finish.mockImplementation(() => new Promise<string>((res) => (resolve = res)));
    await r.start();
    await r.say();
    await settle();
    r.v.dispatch({ type: 'mute' });
    resolve('late words');
    await settle();
    expect(r.deps.send).toHaveBeenCalledWith('late words', 'l1', expect.any(AbortSignal));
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
    r.v.dispatch({ type: 'enable' });
    await settle();
    expect(r.deps.open).not.toHaveBeenCalled();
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
    await vi.advanceTimersByTimeAsync(STT_TIMEOUT_MS + 1010);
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
    expect(none.v.state).toMatchObject({ phase: 'listening', error: 'not-sent', kept: 1 });
    const bad = rig({ send: vi.fn(async () => Promise.reject(new Error('refused'))) });
    await bad.start();
    await bad.say();
    await settle();
    await settle();
    expect(bad.v.state).toMatchObject({ phase: 'listening', error: 'send-failed' });
  });

  it('aborts the wait for a reply when stopped', async () => {
    let signal!: AbortSignal;
    const r = rig({ reply: vi.fn((_t, s: AbortSignal) => ((signal = s), new Promise<null>(() => {}))) });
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
    r.v.dispatch({ type: 'enable' });
    await settle();
    expect(r.deps.open).not.toHaveBeenCalled();
    expect(r.v.state.phase).toBe('off');
    expect(r.states.at(-1)?.phase).toBe('off');
    expect(r.states.at(-1)?.error).toBe('stt-unsupported');
  });

  it('does not stay on speaking when the reply has nothing to say', async () => {
    const r = rig({ reply: vi.fn(async () => ({ id: 'r', text: '![](x.png)' })) });
    r.speaker.speak.mockImplementation((_t, _l, _r, end) => (end(), () => {}));
    await r.start();
    await r.say();
    await settle();
    await settle();
    await settle();
    expect(r.states.at(-1)?.phase).toBe('listening');
  });

  describe('nothing the user says is lost', () => {
    const texts = (r: ReturnType<typeof rig>, ...list: string[]) => {
      for (const x of list) r.sess.finish.mockResolvedValueOnce(x);
    };
    const quiet = () => vi.advanceTimersByTimeAsync(0).then(settle);

    it('sends a sentence of more than a minute whole, as one message', async () => {
      const r = rig();
      await r.start();
      texts(r, 'the first minute', 'and the end');
      r.frames(SPEECH, SPLIT_MS + 5000);
      expect(r.mic.stopCapture).toHaveBeenCalledTimes(1);
      expect(r.mic.startCapture).toHaveBeenCalledTimes(2);
      await quiet();
      expect(r.v.state.phase).toBe('hearing');
      expect(r.deps.send).not.toHaveBeenCalled();
      r.frames(QUIET, 600);
      await quiet();
      expect(r.deps.send).toHaveBeenCalledTimes(1);
      expect(r.deps.send).toHaveBeenCalledWith('the first minute and the end', 'l1', expect.any(AbortSignal));
    });

    it('splits at a pause between words when there is one', async () => {
      const r = rig();
      await r.start();
      r.frames(SPEECH, SPLIT_FROM_MS + 1000);
      expect(r.mic.stopCapture).not.toHaveBeenCalled();
      r.frames(QUIET, 200);
      expect(r.mic.stopCapture).toHaveBeenCalledTimes(1);
      expect(r.v.state.phase).toBe('hearing');
    });

    it('does not split what the browser itself is transcribing', async () => {
      const r = rig();
      Object.assign(r.stt, { kind: 'browser' });
      await r.start();
      r.frames(SPEECH, SPLIT_MS + 5000);
      expect(r.mic.stopCapture).not.toHaveBeenCalled();
      expect(r.v.state.phase).toBe('hearing');
    });

    it('stops hearing when a minute of sound had no word in it', async () => {
      const r = rig();
      await r.start();
      texts(r, '', '');
      r.frames(SPEECH, SPLIT_MS + 1000);
      await quiet();
      expect(r.v.state.phase).not.toBe('hearing');
      r.frames(SPEECH, 60_000);
      await quiet();
      expect(r.v.state.phase).toBe('listening');
      expect(r.deps.send).not.toHaveBeenCalled();
    });

    it('sends a sentence to the session it was started in, though another one is open by the end', async () => {
      const r = rig();
      await r.start();
      r.frames(SPEECH, 400);
      (r.deps.target as ReturnType<typeof vi.fn>).mockReturnValue('l2');
      r.frames(QUIET, 600);
      await quiet();
      expect(r.deps.send).toHaveBeenCalledWith('fix the bug', 'l1', expect.any(AbortSignal));
    });

    it('sends two sentences in the order they were said even when the second is transcribed first', async () => {
      const r = rig();
      await r.start();
      let first!: (t: string) => void;
      r.sess.finish.mockImplementationOnce(() => new Promise<string>((res) => (first = res)));
      texts(r, 'two');
      await r.say();
      await settle();
      await r.say();
      await quiet();
      first('one');
      await quiet();
      expect((r.deps.send as ReturnType<typeof vi.fn>).mock.calls.map((c) => c.slice(0, 2))).toEqual([['one two', 'l1']]);
    });

    it('keeps the audio when the server is down and sends it on Retry', async () => {
      const r = rig();
      await r.start();
      r.sess.finish.mockRejectedValueOnce(new SttError('stt-offline', 'down')).mockRejectedValueOnce(new SttError('stt-offline', 'down'));
      await r.say();
      await quiet();
      expect(r.v.state).toMatchObject({ error: 'stt-offline', kept: 1 });
      r.v.retry();
      expect(r.v.state).toMatchObject({ error: null, phase: 'transcribing' });
      await quiet();
      expect(r.v.state).toMatchObject({ error: 'stt-offline', kept: 1, phase: 'listening' });
      texts(r, 'saved words');
      r.v.retry();
      await quiet();
      expect(r.deps.send).toHaveBeenCalledWith('saved words', 'l1', expect.any(AbortSignal));
      expect(r.v.state).toMatchObject({ error: null, kept: 0 });
      r.v.retry();
      await quiet();
      expect(r.deps.send).toHaveBeenCalledTimes(1);
    });

    async function afterReload(fail = 1) {
      const m = mockIdb();
      const before = rig({ saved: keptStore(m.idb, m.locks) });
      await before.start();
      for (let i = 0; i < fail; i++) {
        before.sess.finish.mockRejectedValueOnce(new SttError('stt-offline', 'down'));
        if (i) before.sess.finish.mockRejectedValueOnce(new SttError('stt-offline', 'down'));
        await before.say();
        await quiet();
      }
      expect(m.data.size).toBe(fail);
      const saved = keptStore(m.idb, m.locks);
      const r = rig({ saved });
      r.v.restore(await saved.load());
      return { r, m, before };
    }

    it('sends what it kept on Retry after a reload, to the session it was said in, and deletes it', async () => {
      const { r, m } = await afterReload();
      expect(r.v.state).toMatchObject({ phase: 'off', kept: 1, error: 'stt-offline' });
      (r.deps.target as ReturnType<typeof vi.fn>).mockReturnValue('l2');
      r.v.retry();
      await quiet();
      await quiet();
      expect(r.deps.send).toHaveBeenCalledWith('fix the bug', 'l1', expect.any(AbortSignal));
      expect(r.v.state).toMatchObject({ kept: 0, error: null });
      expect(m.data.size).toBe(0);
    });

    it('keeps the recording for the next reload while the server stays down', async () => {
      const { r, m } = await afterReload();
      r.sess.finish.mockRejectedValueOnce(new SttError('stt-offline', 'down'));
      r.v.retry();
      await quiet();
      await quiet();
      expect(r.v.state).toMatchObject({ kept: 1, error: 'stt-offline' });
      expect(m.data.size).toBe(1);
    });

    it('sends a recording once when the window it was said in is still open', async () => {
      const { r, before } = await afterReload();
      r.v.retry();
      await quiet();
      await quiet();
      before.v.retry();
      await quiet();
      await quiet();
      expect(r.deps.send).toHaveBeenCalledTimes(1);
      expect(before.deps.send).not.toHaveBeenCalled();
      expect(before.v.state).toMatchObject({ kept: 0, error: null, phase: 'listening' });
    });

    it('deletes what the user discards, also while it is being tried again', async () => {
      const { r, m } = await afterReload(2);
      let answer!: (t: string) => void;
      r.sess.finish.mockImplementationOnce(() => new Promise<string>((res) => (answer = res)));
      r.v.retry();
      await quiet();
      r.v.dispatch({ type: 'dismissError' });
      answer('too late');
      await quiet();
      await quiet();
      expect(r.deps.send).not.toHaveBeenCalled();
      expect(r.v.state.kept).toBe(0);
      expect(m.data.size).toBe(0);
    });

    it('deletes all of what the user discards while the second of two is tried again', async () => {
      const { r, m } = await afterReload(2);
      let answer!: (t: string) => void;
      r.sess.finish.mockRejectedValueOnce(new SttError('stt-offline', 'down')).mockImplementationOnce(() => new Promise<string>((res) => (answer = res)));
      r.v.retry();
      await vi.waitFor(() => expect(answer).toBeTypeOf('function'));
      r.v.dispatch({ type: 'dismissError' });
      answer('too late');
      await quiet();
      await quiet();
      expect(r.v.state.kept).toBe(0);
      expect(m.data.size).toBe(0);
    });

    it.each(['the recording', 'the words'])('keeps %s said to a session of another computer until that one is on screen again', async (what) => {
      let host = 'a';
      const send = vi.fn(async (_t: string, to: string) => {
        if (host === 'b' || what === 'the words') throw new NoSession('refused');
        return { lineId: to, cursor: 1 };
      });
      const m = mockIdb();
      const deps = { send, draft: () => false, host: () => host, takes: () => host === 'a', saved: keptStore(m.idb, m.locks) };
      const before = rig(deps);
      await before.start();
      if (what === 'the recording') before.sess.finish.mockRejectedValueOnce(new SttError('stt-offline', 'down'));
      await before.say();
      await quiet();
      const saved = keptStore(m.idb, m.locks);
      const r = rig({ ...deps, saved });
      r.v.restore(await saved.load());
      host = 'b';
      (r.deps.target as ReturnType<typeof vi.fn>).mockReturnValue('b1');
      send.mockClear();
      for (let i = 0; i < 2; i++) {
        r.v.retry();
        await quiet();
      }
      expect(send).not.toHaveBeenCalled();
      expect(r.v.state).toMatchObject({ kept: 1, error: 'other-host' });
      host = 'a';
      send.mockImplementation(async (_t, to) => ({ lineId: to, cursor: 1 }));
      r.v.retry();
      await quiet();
      await quiet();
      expect(send.mock.calls.map((c) => c[1])).toEqual(['l1']);
      expect(r.v.state.kept).toBe(0);
    });

    describe('with two computers', () => {
      const two = () => {
        const s = { host: 'a', open: true, target: 'l1', refuse: false };
        const m = mockIdb();
        const send = vi.fn(async (_t: string, to: string) => {
          if (s.refuse || to !== s.target || (to === 'l1' && !s.open)) throw new NoSession('refused');
          return { lineId: to, cursor: 1 };
        });
        const deps = { send, draft: () => false, host: () => s.host, target: () => s.target, takes: (id: string) => id === s.target && (id !== 'l1' || s.open) };
        const app = () => rig({ ...deps, saved: keptStore(m.idb, m.locks) });
        const go = (host: string) => Object.assign(s, { host, target: host === 'a' ? 'l1' : 'b1' });
        const reload = async () => {
          const saved = keptStore(m.idb, m.locks);
          const r = rig({ ...deps, saved });
          r.v.restore(await saved.load());
          return r;
        };
        const retry = async (r: ReturnType<typeof rig>) => {
          r.v.retry();
          await quiet();
          await quiet();
        };
        const sent = () => send.mock.calls.map((c) => c[1]);
        return { s, m, app, go, reload, retry, sent };
      };
      const down = () => new SttError('stt-offline', 'down');

      it('knows whose words they are when the user switches in the middle of a long sentence', async () => {
        const { app, go, retry, sent, s } = two();
        const r = app();
        await r.start();
        r.frames(QUIET, 500);
        r.frames(SPEECH, SPLIT_FROM_MS - 1000);
        go('b');
        r.frames(SPEECH, 1500);
        r.frames(QUIET, 200);
        r.frames(SPEECH, 600);
        r.frames(QUIET, 600);
        await quiet();
        await quiet();
        expect(r.v.state.kept).toBeGreaterThan(0);
        await retry(r);
        expect(sent()).not.toContain('b1');
        expect(r.v.state.error).toBe('other-host');
        go('a');
        s.open = true;
        await retry(r);
        expect(sent().at(-1)).toBe('l1');
        expect(r.v.state.kept).toBe(0);
      });

      it('still knows it after a reload, when the session is closed', async () => {
        const { app, go, reload, retry, sent, s } = two();
        const before = app();
        await before.start();
        before.sess.finish.mockRejectedValueOnce(down());
        await before.say();
        await quiet();
        const r = await reload();
        s.open = false;
        await retry(r);
        expect(r.v.state).toMatchObject({ kept: 1, error: 'not-sent' });
        go('b');
        await retry(r);
        expect(sent()).not.toContain('b1');
        expect(r.v.state).toMatchObject({ kept: 1, error: 'other-host' });
      });

      it('still knows it after a reload, when the user switches during the retry', async () => {
        const { app, go, reload, retry, sent } = two();
        const before = app();
        await before.start();
        before.sess.finish.mockRejectedValueOnce(down());
        await before.say();
        await quiet();
        const r = await reload();
        r.sess.finish.mockImplementationOnce(async () => (go('b'), 'fix the bug'));
        await retry(r);
        await retry(r);
        expect(sent()).not.toContain('b1');
        expect(r.v.state).toMatchObject({ kept: 1, error: 'other-host' });
      });

      it('knows it of the other session that Retry was sent to', async () => {
        const { app, go, retry, sent, s } = two();
        const r = app();
        await r.start();
        s.open = false;
        await r.say();
        await quiet();
        s.target = 'l2';
        s.refuse = true;
        await retry(r);
        expect(sent()).toEqual(['l1', 'l2']);
        s.refuse = false;
        go('b');
        await retry(r);
        expect(sent()).toEqual(['l1', 'l2']);
        expect(r.v.state).toMatchObject({ kept: 1, error: 'other-host' });
      });

      it('sends it nowhere else while it is not known which computer is on screen', async () => {
        const { app, go, retry, sent, s } = two();
        const r = app();
        await r.start();
        s.open = false;
        await r.say();
        await quiet();
        go('b');
        s.host = '';
        await retry(r);
        expect(sent()).toEqual(['l1']);
        expect(r.v.state).toMatchObject({ kept: 1, error: 'no-session' });
        s.host = 'b';
        await retry(r);
        expect(r.v.state).toMatchObject({ kept: 1, error: 'other-host' });
      });

      it('sends it to its session when the same computer goes by another name', async () => {
        const { app, retry, sent, s } = two();
        const r = app();
        await r.start();
        r.sess.finish.mockRejectedValueOnce(down());
        await r.say();
        await quiet();
        s.host = 'a.lan';
        await retry(r);
        expect(sent()).toEqual(['l1']);
        expect(r.v.state.kept).toBe(0);
      });

      it('sends what is for this computer and says that the rest waits for the other', async () => {
        const { app, go, sent, m } = two();
        const r = app();
        await r.start();
        r.sess.finish.mockRejectedValueOnce(down());
        await r.say();
        await quiet();
        go('b');
        await r.say();
        await quiet();
        expect(sent()).toEqual(['b1']);
        expect(r.v.state).toMatchObject({ kept: 1, error: 'other-host' });
        r.v.dispatch({ type: 'dismissError' });
        await quiet();
        expect(r.v.state.kept).toBe(0);
        expect(m.data.size).toBe(0);
      });
    });

    it('sends the words to the session they were for when it can take them again', async () => {
      let there = false;
      const send = vi.fn(async (_t: string, to: string) => {
        if (!there) throw new NoSession('not loaded');
        return { lineId: to, cursor: 1 };
      });
      const r = rig({ send, draft: () => there, takes: () => there });
      await r.start();
      await r.say();
      await quiet();
      expect(r.v.state).toMatchObject({ kept: 1, error: 'not-sent' });
      there = true;
      (r.deps.target as ReturnType<typeof vi.fn>).mockReturnValue('l2');
      send.mockClear();
      r.v.retry();
      await quiet();
      expect(send.mock.calls.map((c) => c[1])).toEqual(['l1']);
    });

    it('sends the kept audio with the next sentence once the server is back', async () => {
      const r = rig();
      await r.start();
      r.sess.finish.mockRejectedValueOnce(new SttError('stt-offline', 'down'));
      await r.say();
      await quiet();
      texts(r, 'new words', 'old words');
      await r.say();
      await quiet();
      expect(r.deps.send).toHaveBeenCalledWith('old words new words', 'l1', expect.any(AbortSignal));
      expect(r.v.state).toMatchObject({ error: null, kept: 0 });
    });

    it('closes the microphone rather than keep recording for a server that stays down', async () => {
      const r = rig({ pcmMs: MAX_KEPT_MS });
      await r.start();
      r.sess.finish.mockRejectedValue(new SttError('stt-offline', 'down'));
      await r.say();
      await quiet();
      expect(r.v.state.muted).toBe(false);
      await r.say();
      await quiet();
      expect(r.v.state).toMatchObject({ muted: true, kept: 2 });
    });

    it('puts what the browser heard before failing in the message box', async () => {
      const r = rig();
      Object.assign(r.stt, { kind: 'browser' });
      await r.start();
      r.sess.finish.mockRejectedValueOnce(new SttError('stt-offline', 'network', 'half a')).mockRejectedValueOnce(new SttError('stt-offline', 'network'));
      await r.say();
      await quiet();
      expect(r.deps.draft).toHaveBeenCalledWith('half a', 'l1', false);
      expect(r.v.state).toMatchObject({ error: 'stt-partial', kept: 0 });
      await r.say();
      await quiet();
      expect(r.v.state.error).toBe('stt-lost');
    });

    it('puts a message the agent did not take in the message box of its session', async () => {
      const r = rig({ send: vi.fn(async () => Promise.reject(new Error('refused'))) });
      await r.start();
      await r.say();
      await quiet();
      expect(r.deps.draft).toHaveBeenCalledWith('fix the bug', 'l1', false);
      expect(r.v.state).toMatchObject({ error: 'send-failed', kept: 0 });
    });

    it('keeps words said with no session open, and sends them to the one opened next', async () => {
      const target = vi.fn((): string | null => null);
      const r = rig({ target });
      await r.start();
      await r.say();
      await quiet();
      expect(r.deps.send).not.toHaveBeenCalled();
      expect(r.v.state).toMatchObject({ error: 'no-session', kept: 1 });
      r.v.retry();
      await quiet();
      expect(r.v.state).toMatchObject({ error: 'no-session', kept: 1 });
      target.mockReturnValue('l9');
      r.v.retry();
      await quiet();
      expect(r.deps.send).toHaveBeenCalledWith('fix the bug', 'l9', expect.any(AbortSignal));
    });

    it('never moves the words of a closed session to another one unless asked', async () => {
      const send = vi.fn(async (_t: string, to: string) => (to === 'l1' ? Promise.reject(new NoSession('gone')) : { lineId: to, cursor: 1 }));
      const r = rig({ send });
      await r.start();
      await r.say();
      await quiet();
      expect(r.v.state).toMatchObject({ error: 'not-sent', kept: 1 });
      (r.deps.target as ReturnType<typeof vi.fn>).mockReturnValue('l2');
      texts(r, 'for two');
      await r.say();
      await quiet();
      expect(send.mock.calls.filter((c) => c[1] === 'l2').map((c) => c[0])).toEqual(['for two']);
      r.v.retry();
      await quiet();
      expect(send).toHaveBeenLastCalledWith('fix the bug', 'l2', expect.any(AbortSignal));
    });

    it('keeps the last words when the microphone is unplugged or voice is stopped mid-sentence', async () => {
      for (const end of [(r: ReturnType<typeof rig>) => r.handlers().onLost(), (r: ReturnType<typeof rig>) => r.v.dispatch({ type: 'disable' })]) {
        const r = rig({ draft: vi.fn(() => false) });
        await r.start();
        r.frames(SPEECH, 400);
        end(r);
        await quiet();
        expect(r.deps.draft).toHaveBeenCalledWith('fix the bug', 'l1', true);
        expect(r.v.state).toMatchObject({ phase: 'off', kept: 1 });
        r.v.dispatch({ type: 'dismissError' });
        r.v.retry();
        await quiet();
        expect(r.v.state).toMatchObject({ kept: 0, error: null });
      }
    });
  });

  describe('one failure does not take the next sentences down', () => {
    const quiet = () => vi.advanceTimersByTimeAsync(0).then(settle);

    it('gives up on a send that never ends, says so, and sends the next sentence', async () => {
      const send = vi.fn(async (_t: string, to: string) => ({ lineId: to, cursor: 1 }));
      send.mockImplementationOnce(() => new Promise(() => {}));
      const r = rig({ send });
      await r.start();
      await r.say();
      await quiet();
      r.sess.finish.mockResolvedValue('and the next');
      await r.say();
      await quiet();
      expect(send).toHaveBeenCalledTimes(1);
      const late = (send.mock.calls[0] as unknown as [string, string, AbortSignal])[2];
      expect(late.aborted).toBe(false);
      await vi.advanceTimersByTimeAsync(SEND_TIMEOUT_MS);
      expect(late.aborted).toBe(true);
      expect(r.deps.draft).toHaveBeenCalledWith('fix the bug', 'l1', false);
      expect(r.states.some((s) => s.error === 'send-unsure')).toBe(true);
      expect(send).toHaveBeenLastCalledWith('and the next', 'l1', expect.any(AbortSignal));
    });

    it('does not make a session wait for the send of another one', async () => {
      const send = vi.fn((_t: string, to: string) => (to === 'l1' ? new Promise<Ticket>(() => {}) : Promise.resolve({ lineId: to, cursor: 1 })));
      const r = rig({ send });
      await r.start();
      await r.say();
      await quiet();
      (r.deps.target as ReturnType<typeof vi.fn>).mockReturnValue('l2');
      await r.say();
      await quiet();
      expect(send.mock.calls.map((c) => c[1])).toEqual(['l1', 'l2']);
    });

    it('sends what was kept on Retry even once voice is stopped', async () => {
      const r = rig({ draft: vi.fn(() => false) });
      await r.start();
      r.frames(SPEECH, 400);
      r.v.dispatch({ type: 'disable' });
      await quiet();
      expect(r.v.state).toMatchObject({ phase: 'off', error: 'not-sent', kept: 1 });
      r.v.retry();
      await quiet();
      expect(r.deps.send).toHaveBeenCalledTimes(1);
      expect(r.deps.reply).not.toHaveBeenCalled();
      expect(r.v.state).toMatchObject({ phase: 'off', error: null, kept: 0 });
    });

    it('goes on speaking while kept words are tried again', async () => {
      const r = rig();
      await r.start();
      r.sess.finish.mockRejectedValueOnce(new SttError('stt-offline', 'down'));
      await r.say();
      await quiet();
      r.v.dispatch({ type: 'reply', text: 'All done.' });
      expect(r.v.state.phase).toBe('speaking');
      r.v.retry();
      await quiet();
      expect(r.v.state.phase).toBe('speaking');
      expect(r.deps.send).toHaveBeenCalledTimes(1);
      r.endSpeech();
      expect(r.v.state.phase).toBe('speaking');
      expect(r.speaker.speak).toHaveBeenCalledTimes(2);
    });

    it('keeps the recording and goes on listening when the server was removed from the settings', async () => {
      const r = rig();
      await r.start();
      r.sess.finish.mockRejectedValueOnce(new SttError('stt-offline', 'down'));
      await r.say();
      await quiet();
      Object.assign(r.stt, { kind: 'browser' });
      r.v.retry();
      await quiet();
      expect(r.v.state).toMatchObject({ phase: 'listening', error: 'stt-offline', kept: 1 });
    });

    it('says the words are kept when neither the recognition nor the message box worked', async () => {
      const r = rig({ draft: vi.fn(() => false) });
      Object.assign(r.stt, { kind: 'browser' });
      await r.start();
      r.sess.finish.mockRejectedValueOnce(new SttError('stt-offline', 'network', 'half a'));
      await r.say();
      await quiet();
      expect(r.v.state).toMatchObject({ phase: 'listening', error: 'not-sent', kept: 1 });
    });

    it('does not take a message for refused when reading its reply fails', async () => {
      const r = rig();
      r.speaker.speak.mockImplementationOnce(() => {
        throw new Error('no voice');
      });
      await r.start();
      await r.say();
      await quiet();
      await quiet();
      expect(r.deps.draft).not.toHaveBeenCalled();
      expect(r.v.state).toMatchObject({ phase: 'listening', error: null });
      const lost = rig({ reply: vi.fn(async () => Promise.reject(new Error('down'))) });
      await lost.start();
      await lost.say();
      await quiet();
      expect(lost.deps.draft).not.toHaveBeenCalled();
      expect(lost.v.state).toMatchObject({ phase: 'listening', error: null, awaiting: 0 });
    });

    it('keeps the words when the message box cannot take them, and sends them on Retry', async () => {
      const send = vi.fn(async (_t: string, to: string) => ({ lineId: to, cursor: 1 }));
      send.mockImplementationOnce(() => Promise.reject(new Error('refused')));
      const r = rig({
        send,
        draft: vi.fn(() => {
          throw new Error('full');
        }),
      });
      await r.start();
      await r.say();
      await quiet();
      expect(r.v.state).toMatchObject({ phase: 'listening', error: 'not-sent', kept: 1 });
      r.v.retry();
      await quiet();
      expect(send).toHaveBeenLastCalledWith('fix the bug', 'l1', expect.any(AbortSignal));
      expect(r.v.state).toMatchObject({ error: null, kept: 0 });
    });

    it('goes on when an effect throws', async () => {
      const log = vi.spyOn(console, 'error').mockImplementation(() => {});
      const r = rig();
      (r.mic.startCapture as ReturnType<typeof vi.fn>).mockImplementationOnce(() => {
        throw new Error('gone');
      });
      await r.start();
      await r.say();
      await quiet();
      expect(log).toHaveBeenCalled();
      expect(r.deps.send).toHaveBeenCalledWith('fix the bug', 'l1', expect.any(AbortSignal));
      log.mockRestore();
    });

    it('saves what the browser had recognised when it never ends', async () => {
      const r = rig();
      Object.assign(r.stt, { kind: 'browser' });
      Object.assign(r.sess, { heard: () => 'rename the login page' });
      r.sess.finish.mockImplementation(() => new Promise(() => {}));
      await r.start();
      await r.say();
      await vi.advanceTimersByTimeAsync(STT_TIMEOUT_MS + 1010);
      expect(r.deps.draft).toHaveBeenCalledWith('rename the login page', 'l1', false);
      expect(r.v.state.error).toBe('stt-partial');
    });

    it('does not send what was discarded while it was being tried again', async () => {
      const r = rig();
      await r.start();
      r.sess.finish.mockRejectedValueOnce(new SttError('stt-offline', 'down'));
      await r.say();
      await quiet();
      let answer!: (t: string) => void;
      r.sess.finish.mockImplementationOnce(() => new Promise<string>((res) => (answer = res)));
      r.v.retry();
      await quiet();
      r.v.dispatch({ type: 'dismissError' });
      answer('never mind');
      await quiet();
      expect(r.deps.send).not.toHaveBeenCalled();
      expect(r.v.state).toMatchObject({ phase: 'listening', kept: 0, error: null });
    });

    it('goes on right where the last part stopped when a long sentence is split', async () => {
      const r = rig();
      await r.start();
      r.frames(SPEECH, SPLIT_MS + 5000);
      expect((r.mic.startCapture as ReturnType<typeof vi.fn>).mock.calls).toEqual([[BACK_MS], [0]]);
    });
  });

  describe('replies are read whatever the user does meanwhile', () => {
    it('reads only the new words of a reply that grew', async () => {
      let more!: (r: Reply) => void;
      const r = rig({ reply: vi.fn((_t, _s, m) => ((more = m), new Promise<Reply | null>(() => {}))) });
      await r.start();
      await r.say();
      await settle();
      await settle();
      more({ id: 'q', text: 'May I run it?' });
      more({ id: 'q', text: 'May I run it? It deletes a file.' });
      r.endSpeech();
      expect(r.speaker.speak.mock.calls.map((c) => c[0])).toEqual(['May I run it?', 'It deletes a file.']);
    });

    it('reads a question of the agent, then its reply, each once', async () => {
      let more!: (r: Reply) => void;
      let done!: (r: Reply | null) => void;
      const r = rig({ reply: vi.fn((_t, _s, m) => ((more = m), new Promise<Reply | null>((res) => (done = res)))) });
      await r.start();
      await r.say();
      await settle();
      await settle();
      more({ id: 'q', text: 'May I run it?' });
      more({ id: 'q', text: 'May I run it?' });
      expect(r.speaker.speak).toHaveBeenCalledTimes(1);
      r.endSpeech();
      expect(r.v.state.phase).toBe('waiting');
      done({ id: 'a', text: 'It ran.' });
      await settle();
      expect(r.speaker.speak).toHaveBeenLastCalledWith('It ran.', 'en', 1, expect.any(Function), expect.any(Function));
      r.endSpeech();
      expect(r.v.state.phase).toBe('listening');
    });

    it('reads two replies that carry the same id and the same words', async () => {
      const r = rig({ reply: vi.fn(async () => ({ id: 'a:0', text: 'Done.' })) });
      await r.start();
      for (let i = 0; i < 2; i++) {
        await r.say();
        await settle();
        await settle();
        r.endSpeech();
        r.frames(QUIET, 3000);
        await vi.advanceTimersByTimeAsync(3000);
      }
      expect(r.speaker.speak).toHaveBeenCalledTimes(2);
    });

    it('reads the first reply after a second message was sent, then the second', async () => {
      const done: ((r: Reply) => void)[] = [];
      const r = rig({ reply: vi.fn(() => new Promise<Reply | null>((res) => void done.push(res))) });
      await r.start();
      for (let i = 0; i < 2; i++) {
        await r.say();
        await settle();
        await settle();
      }
      expect(done).toHaveLength(2);
      done[0]({ id: '1', text: 'First.' });
      done[1]({ id: '2', text: 'Second.' });
      await settle();
      r.endSpeech();
      r.endSpeech();
      expect(r.speaker.speak.mock.calls.map((c) => c[0])).toEqual(['First.', 'Second.']);
    });
  });

  it('reports the server as offline when recognition times out and cancels it', async () => {
    const r = rig();
    r.sess.finish.mockImplementation(() => new Promise(() => {}));
    await r.start();
    await r.say();
    await vi.advanceTimersByTimeAsync(STT_TIMEOUT_MS + 1010);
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

  it('remembers the speakers, not the user who cut the reply', async () => {
    const save = vi.fn();
    const r = rig({ heardBack: { load: () => ({ silent: true, known: QUIET }), save } });
    await r.start();
    await r.say();
    await settle();
    await settle();
    expect(r.v.state.phase).toBe('speaking');
    r.frames(QUIET, 1000);
    r.frames(SPEECH, 3000);
    r.frames(QUIET, 600);
    await settle();
    await settle();
    expect(save).toHaveBeenLastCalledWith({ silent: true, known: QUIET });
  });

  it('remembers when voice stops whether the speakers are heard back', async () => {
    const save = vi.fn();
    const r = rig({ heardBack: { load: () => null, save } });
    await r.start();
    await r.say();
    await settle();
    await settle();
    r.frames(QUIET, 3000);
    r.endSpeech();
    r.frames(QUIET, 1000);
    r.v.dispatch({ type: 'disable' });
    expect(save).toHaveBeenLastCalledWith({ silent: true, known: QUIET });
    const known = save.mock.calls.length;
    expect(known).toBe(2);
    const next = rig({ heardBack: { load: () => ({ silent: true, known: QUIET }), save } });
    await next.start();
    await next.say();
    await settle();
    await settle();
    expect(next.v.state.phase).toBe('speaking');
    next.frames(0.03, 400);
    expect(next.v.state.phase).toBe('hearing');
  });

  describe('echo of the spoken reply', () => {
    const REPLY = 'I added the regression test in the login test file. It fails on the old code and passes with the fix.';

    async function speaking(r: ReturnType<typeof rig>) {
      await r.start();
      await r.say();
      await settle();
      await settle();
      await settle();
      expect(r.v.state.phase).toBe('speaking');
    }

    async function interrupt(r: ReturnType<typeof rig>, heard: string, ms = 600) {
      r.sess.finish.mockResolvedValue(heard);
      r.frames(QUIET, 2000);
      vi.setSystemTime(Date.now() + 2000);
      r.frames(0.4, ms);
      r.frames(QUIET, 1200);
      await settle();
      await settle();
    }

    it('does not send the garbled start of its own reply', async () => {
      const r = rig({ reply: vi.fn(async () => ({ id: 'r', text: REPLY })) });
      await speaking(r);
      r.startSpeech();
      await interrupt(r, 'I edit.', 400);
      expect(r.deps.send).toHaveBeenCalledTimes(1);
      expect(r.v.state.ignored).toEqual({ text: 'I edit.', to: 'l1' });
    });

    it('does not send a recognizer hallucination heard over the reply', async () => {
      const r = rig({ reply: vi.fn(async () => ({ id: 'r', text: REPLY })) });
      await speaking(r);
      await interrupt(r, 'Thank you very much.', 400);
      expect(r.deps.send).toHaveBeenCalledTimes(1);
    });

    it.each(['It fails on the new code and passes with the fix.', 'Do not add the regression test in the login test file, it fails on the old code.'])('delivers %j whole when the user says it over the reply', async (said) => {
      const r = rig({ reply: vi.fn(async () => ({ id: 'r', text: REPLY })) });
      await speaking(r);
      r.startSpeech();
      await interrupt(r, said, 2500);
      expect(r.speaker.stop).toHaveBeenCalled();
      expect(r.deps.send).toHaveBeenLastCalledWith(said, 'l1', expect.any(AbortSignal));
    });

    async function failedEcho() {
      const r = rig({ reply: vi.fn(async () => ({ id: 'r', text: REPLY })) });
      await speaking(r);
      r.startSpeech();
      const say = r.sess.finish.getMockImplementation()!;
      r.sess.finish.mockImplementationOnce(async () => Promise.reject(new SttError('stt-offline', 'down')));
      r.frames(QUIET, 2000);
      vi.setSystemTime(Date.now() + 2000);
      r.frames(0.4, 400);
      r.frames(QUIET, 1200);
      await settle();
      await settle();
      expect(r.v.state).toMatchObject({ error: 'stt-offline', kept: 1 });
      r.sess.finish.mockImplementation(say);
      vi.setSystemTime(Date.now() + 20_000);
      return r;
    }

    it('does not send an echo whose transcription failed with the next sentence', async () => {
      const r = await failedEcho();
      r.sess.finish.mockResolvedValueOnce('use staging').mockResolvedValueOnce('I edit.');
      r.frames(QUIET, 3000);
      await r.say();
      await settle();
      await settle();
      expect(r.deps.send).toHaveBeenLastCalledWith('use staging', 'l1', expect.any(AbortSignal));
      expect(r.deps.draft).toHaveBeenCalledWith('I edit.', 'l1', true);
      expect(r.v.state).toMatchObject({ kept: 0, ignored: null });
    });

    it('shows an echo in the pill instead of sending it on Retry, and sends real words', async () => {
      const r = await failedEcho();
      r.sess.finish.mockResolvedValueOnce('I edit.');
      r.v.retry();
      await settle();
      await settle();
      expect(r.deps.send).toHaveBeenCalledTimes(1);
      expect(r.v.state).toMatchObject({ kept: 0, pending: 0, error: null, phase: 'listening', ignored: { text: 'I edit.', to: 'l1' } });
      r.v.dispatch({ type: 'sendIgnored' });
      await settle();
      expect(r.deps.send).toHaveBeenLastCalledWith('I edit.', 'l1', expect.any(AbortSignal));
      const again = await failedEcho();
      again.sess.finish.mockResolvedValueOnce('No, stop.');
      again.v.retry();
      await settle();
      await settle();
      expect(again.deps.send).toHaveBeenLastCalledWith('No, stop.', 'l1', expect.any(AbortSignal));
    });

    it.each([true, false])('never sends an echo to another session when its own is closed (voice on: %s)', async (on) => {
      const r = await failedEcho();
      r.deps.draft = vi.fn((_text: string, to: string) => to !== 'l1');
      (r.deps.target as ReturnType<typeof vi.fn>).mockReturnValue('l2');
      r.sess.finish.mockResolvedValueOnce('I edit.');
      r.v.retry();
      await settle();
      await settle();
      r.v.dispatch({ type: 'disable' });
      expect(r.v.state).toMatchObject({ kept: 1, error: 'not-sent' });
      if (on) await r.start();
      r.v.retry();
      await settle();
      await settle();
      expect(r.deps.send).toHaveBeenCalledTimes(1);
      expect(r.v.state).toMatchObject({ kept: 0, pending: 0 });
      if (on) expect(r.v.state.ignored).toEqual({ text: 'I edit.', to: 'l2' });
      else expect(r.deps.draft).toHaveBeenLastCalledWith('I edit.', 'l2', true);
    });

    it('does not send the part of an echo a recognizer gave before it failed to another session', async () => {
      const r = rig({ reply: vi.fn(async () => ({ id: 'r', text: REPLY })) });
      await speaking(r);
      r.startSpeech();
      (r.stt as { kind: string }).kind = 'browser';
      r.deps.draft = vi.fn(() => false);
      r.sess.finish.mockRejectedValueOnce(new SttError('stt-offline', 'network', 'I added the'));
      r.frames(QUIET, 2000);
      vi.setSystemTime(Date.now() + 1000);
      r.frames(0.4, 400);
      r.frames(QUIET, 1200);
      await settle();
      await settle();
      expect(r.v.state.kept).toBe(1);
      (r.deps.target as ReturnType<typeof vi.fn>).mockReturnValue('l2');
      r.v.retry();
      await settle();
      await settle();
      expect(r.deps.send).toHaveBeenCalledTimes(1);
      expect(r.v.state.ignored).toEqual({ text: 'I added the', to: 'l2' });
    });

    it('leaves an echo in the message box on Retry once voice is off', async () => {
      const r = await failedEcho();
      r.v.dispatch({ type: 'disable' });
      r.sess.finish.mockResolvedValueOnce('I edit.');
      r.v.retry();
      await settle();
      await settle();
      expect(r.deps.send).toHaveBeenCalledTimes(1);
      expect(r.deps.draft).toHaveBeenCalledWith('I edit.', 'l1', true);
    });

    it('puts what it took for the reply in the message box when the user goes on or stops voice', async () => {
      const r = rig({ reply: vi.fn(async () => ({ id: 'r', text: REPLY })) });
      await speaking(r);
      await interrupt(r, 'I edit.', 400);
      r.sess.finish.mockResolvedValue('Use staging');
      r.frames(QUIET, 3000);
      vi.setSystemTime(Date.now() + 9000);
      await r.say();
      await settle();
      await settle();
      expect(r.deps.send).toHaveBeenLastCalledWith('Use staging', 'l1', expect.any(AbortSignal));
      expect(r.deps.draft).toHaveBeenCalledWith('I edit.', 'l1', true);
      expect(r.v.state.ignored).toBeNull();
    });

    it('delivers the same words once the reply is over, even when they quote it', async () => {
      const r = rig({ reply: vi.fn(async () => ({ id: 'r', text: REPLY })) });
      await speaking(r);
      r.endSpeech();
      await vi.advanceTimersByTimeAsync(2000);
      r.sess.finish.mockResolvedValue('Fix the old code so it passes with the fix.');
      r.frames(QUIET, 600);
      await r.say();
      await settle();
      await settle();
      expect(r.deps.send).toHaveBeenLastCalledWith('Fix the old code so it passes with the fix.', 'l1', expect.any(AbortSignal));
    });
  });

  describe('microphone permission wait', () => {
    const pending = () => {
      let grant!: (m: unknown) => void;
      let deny!: (e: unknown) => void;
      const p = new Promise((res, rej) => ((grant = res), (deny = rej)));
      return { p, grant, deny };
    };

    it('reports waiting as soon as the first microphone request starts and clears it on grant', async () => {
      const g = pending();
      const onMicWait = vi.fn();
      const r = rig({ open: vi.fn(() => g.p as never), onMicWait });
      r.v.dispatch({ type: 'enable' });
      expect(onMicWait).toHaveBeenLastCalledWith(true);
      g.grant(r.mic);
      await settle();
      expect(onMicWait).toHaveBeenLastCalledWith(false);
      expect(onMicWait).toHaveBeenCalledTimes(2);
    });

    it('does not flash waiting when the microphone is opened again after it worked once', async () => {
      const onMicWait = vi.fn();
      const r = rig({ onMicWait });
      await r.start();
      onMicWait.mockClear();
      r.v.dispatch({ type: 'suspend' });
      r.v.dispatch({ type: 'resume' });
      await vi.advanceTimersByTimeAsync(MIC_WAIT_MS - 50);
      expect(onMicWait).not.toHaveBeenCalled();
    });

    it('reports waiting on a reopen that stays pending past the grace period', async () => {
      const g = pending();
      const onMicWait = vi.fn();
      const r = rig({ onMicWait });
      await r.start();
      (r.deps.open as ReturnType<typeof vi.fn>).mockReturnValueOnce(g.p);
      onMicWait.mockClear();
      r.v.dispatch({ type: 'suspend' });
      r.v.dispatch({ type: 'resume' });
      await vi.advanceTimersByTimeAsync(MIC_WAIT_MS + 10);
      expect(onMicWait).toHaveBeenLastCalledWith(true);
    });

    it('clears waiting when the permission is denied', async () => {
      const g = pending();
      const onMicWait = vi.fn();
      const r = rig({ open: vi.fn(() => g.p as never), onMicWait });
      r.v.dispatch({ type: 'enable' });
      g.deny(Object.assign(new Error('no'), { code: 'mic-denied' }));
      await settle();
      expect(onMicWait).toHaveBeenLastCalledWith(false);
      expect(r.v.state.error).toBe('mic-denied');
    });

    it('asks for the microphone once when the app is hidden and shown again while the prompt is open', async () => {
      const g = pending();
      const open = vi.fn(() => g.p as never);
      const r = rig({ open });
      r.v.dispatch({ type: 'enable' });
      await vi.advanceTimersByTimeAsync(MIC_WAIT_MS + 10);
      r.v.dispatch({ type: 'suspend' });
      r.v.dispatch({ type: 'resume' });
      expect(open).toHaveBeenCalledTimes(1);
      await vi.advanceTimersByTimeAsync(MIC_WAIT_MS + 10);
      g.deny(Object.assign(new Error('no'), { code: 'mic-denied' }));
      await settle();
      expect(open).toHaveBeenCalledTimes(1);
      expect(r.v.state.error).toBe('mic-denied');
    });

    it('reports a denial that arrives while the app is hidden instead of asking again on return', async () => {
      const g = pending();
      const open = vi.fn(() => g.p as never);
      const r = rig({ open });
      r.v.dispatch({ type: 'enable' });
      r.v.dispatch({ type: 'suspend' });
      g.deny(Object.assign(new Error('no'), { code: 'mic-denied' }));
      await settle();
      r.v.dispatch({ type: 'resume' });
      await settle();
      expect(open).toHaveBeenCalledTimes(1);
      expect(r.v.state.error).toBe('mic-denied');
    });

    it('closes a microphone granted while the app is hidden and opens it again on return', async () => {
      const g = pending();
      const open = vi.fn().mockReturnValueOnce(g.p);
      const r = rig({ open });
      open.mockImplementation(async () => r.mic);
      r.v.dispatch({ type: 'enable' });
      await settle();
      r.v.dispatch({ type: 'suspend' });
      g.grant(r.mic);
      await settle();
      expect(r.mic.close).toHaveBeenCalledTimes(1);
      r.v.dispatch({ type: 'resume' });
      await settle();
      expect(open).toHaveBeenCalledTimes(2);
      expect(r.v.state.phase).toBe('listening');
    });

    it('shows the wait again after returning to the app while the prompt is still open', async () => {
      const g = pending();
      const onMicWait = vi.fn();
      const r = rig({ open: vi.fn(() => g.p as never), onMicWait });
      r.v.dispatch({ type: 'enable' });
      r.v.dispatch({ type: 'suspend' });
      expect(onMicWait).toHaveBeenLastCalledWith(false);
      r.v.dispatch({ type: 'resume' });
      expect(onMicWait).toHaveBeenLastCalledWith(true);
    });

    it('clears waiting when voice is stopped while the prompt is open', async () => {
      const g = pending();
      const onMicWait = vi.fn();
      const r = rig({ open: vi.fn(() => g.p as never), onMicWait });
      r.v.dispatch({ type: 'enable' });
      r.v.dispatch({ type: 'disable' });
      expect(onMicWait).toHaveBeenLastCalledWith(false);
      g.grant(r.mic);
      await settle();
      expect(r.mic.close).toHaveBeenCalled();
    });
  });
});
