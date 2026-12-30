import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { awaitReply, type AgentPort } from '../voice/agent';
import { QUIET, rig, SPEECH } from '../voice/mock-rig';

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

describe('voice costs nothing while silent', () => {
  it('starts no recognition, capture, request or state change however long the room stays quiet', async () => {
    for (const seconds of [60, 600]) {
      const r = rig();
      await r.start();
      const before = r.states.length;
      r.frames(QUIET, seconds * 1000);
      expect(r.states.length).toBe(before);
      expect(r.stt.start).not.toHaveBeenCalled();
      expect(r.mic.startCapture).not.toHaveBeenCalled();
      expect(r.deps.send).not.toHaveBeenCalled();
      expect(r.speaker.speak).not.toHaveBeenCalled();
    }
  });

  it('does not touch the recognizer for steady background noise after calibration', async () => {
    const r = rig();
    r.v.dispatch({ type: 'enable' });
    await vi.advanceTimersByTimeAsync(0);
    r.frames(0.02, 120_000);
    expect(r.stt.start).not.toHaveBeenCalled();
  });

  it('stops capturing when a fan or music starts and never lets it run turn after turn', async () => {
    const r = rig();
    await r.start();
    r.frames(0.05, 185_000);
    expect((r.stt.start as ReturnType<typeof vi.fn>).mock.calls.length).toBeLessThanOrEqual(2);
    const before = (r.stt.start as ReturnType<typeof vi.fn>).mock.calls.length;
    r.frames(0.05, 600_000);
    expect((r.stt.start as ReturnType<typeof vi.fn>).mock.calls.length).toBe(before);
  });

  it('opens the microphone once and closes it when hidden, never polling while off', async () => {
    const r = rig();
    await r.start();
    r.v.dispatch({ type: 'suspend' });
    r.frames(SPEECH, 10_000);
    expect(r.mic.startCapture).not.toHaveBeenCalled();
    expect(r.deps.open).toHaveBeenCalledTimes(1);
  });

  it('scales the work of a conversation with the number of turns, not the audio length', async () => {
    const counts: number[] = [];
    for (const turns of [1, 10]) {
      const r = rig();
      await r.start();
      for (let i = 0; i < turns; i++) {
        r.frames(SPEECH, 400);
        r.frames(QUIET, 600);
        await vi.advanceTimersByTimeAsync(0);
        await vi.advanceTimersByTimeAsync(0);
        await vi.advanceTimersByTimeAsync(0);
        r.endSpeech();
        r.frames(QUIET, 3000);
      }
      expect((r.stt.start as ReturnType<typeof vi.fn>).mock.calls.length).toBe(turns);
      counts.push(r.states.length);
    }
    expect(counts[1] / counts[0]).toBeLessThanOrEqual(10.5);
  });

  it('fetches no chat while the agent is busy, whatever the event rate', async () => {
    const chat = vi.fn(async () => ({ cursor: 1, entries: [] }) as never);
    let fire: () => void = () => {};
    const port: AgentPort = {
      selectedLine: () => 'l',
      state: () => ({ busy: true, needsInput: false }),
      broadcast: vi.fn(),
      chat,
      onActivity: (fn) => ((fire = fn), () => {}),
    };
    const ctl = new AbortController();
    const p = awaitReply(port, { lineId: 'l', cursor: 0 }, ctl.signal);
    for (let i = 0; i < 500; i++) {
      fire();
      await vi.advanceTimersByTimeAsync(300);
    }
    expect(chat).not.toHaveBeenCalled();
    ctl.abort();
    await p;
  });
});
