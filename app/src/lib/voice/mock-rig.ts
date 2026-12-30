import { vi } from 'vitest';
import { NoSession, VoiceSession, type VoiceConfig, type VoiceDeps } from './core';
import type { Mic, MicHandlers } from './mic';
import type { Stt, Utterance } from './stt';
import type { TurnState } from './turn';
import { FRAME_MS } from './vad';

export const SPEECH = 0.12;
export const QUIET = 0.003;

export function rig(over: Partial<VoiceDeps> & { text?: string; pcmMs?: number } = {}) {
  let h!: MicHandlers;
  const states: TurnState[] = [];
  const mic: Mic = {
    startCapture: vi.fn(),
    stopCapture: vi.fn(async (): Promise<Utterance> => ({ pcm: new Float32Array(((over.pcmMs ?? 1000) / 1000) * 16000), rate: 16000 })),
    close: vi.fn(),
  };
  const sess = { finish: vi.fn(async () => over.text ?? 'fix the bug'), cancel: vi.fn() };
  const stt: Stt = { kind: 'endpoint', start: vi.fn(() => sess) };
  let replies = 0;
  let ended: () => void = () => {};
  let started: () => void = () => {};
  const speaker = { supported: true, speak: vi.fn((_t: string, _l: string, _r: number, end: () => void, onStart?: () => void) => ((ended = end), (started = onStart ?? (() => {})))), stop: vi.fn() };
  const cfg: VoiceConfig = { silenceMs: 400, speak: true, lang: 'en', rate: 1 };
  const deps: VoiceDeps = {
    open: vi.fn(async (handlers: MicHandlers) => {
      h = handlers;
      return mic;
    }),
    speaker,
    stt: () => stt,
    target: vi.fn(() => 'l1'),
    send: vi.fn(async (_text: string, to: string) => ({ lineId: to, cursor: 1 })),
    reply: vi.fn(async () => ({ id: `r${++replies}`, text: 'All done.' })),
    draft: vi.fn(() => true),
    config: () => cfg,
    words: () => ({ code: 'code', more: 'more' }),
    onState: (s) => states.push(s),
    ...over,
  };
  const v = new VoiceSession(deps);
  const frames = (level: number, ms: number) => {
    const n = ms / FRAME_MS;
    for (let i = 0; i < n; i += 5) h.onFrames(Array(Math.min(5, n - i)).fill(level));
  };
  return {
    v,
    mic,
    stt,
    sess,
    speaker,
    deps,
    cfg,
    states,
    frames,
    handlers: () => h,
    endSpeech: () => ended(),
    startSpeech: () => started(),
    async start() {
      v.dispatch({ type: 'enable' });
      await vi.advanceTimersByTimeAsync(0);
      frames(QUIET, 600);
    },
    async say(ms = 400) {
      frames(SPEECH, ms);
      frames(QUIET, 600);
    },
  };
}

export { NoSession };
