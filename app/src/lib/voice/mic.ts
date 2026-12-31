import { CAPTURE_RATE, type Utterance } from './stt';
import { concat } from './wav';
import { WORKLET_NAME, WORKLET_URL } from './worklet';
import { FRAME_MS } from './vad';
import { echoFreeMic, stopEchoFree } from './echo-free';
import { errorText } from '../error-text';

export type MicFailure = 'mic-denied' | 'mic-unavailable' | 'mic-blocked';

export const RESUME_MS = 2000;
export const LAST_WORDS_MS = 300;
export const STOP_MS = 2000;

export class MicError extends Error {
  constructor(
    readonly code: MicFailure,
    message: string,
  ) {
    super(message);
  }
}

export interface Mic {
  /** Starts `backMs` ago, at most a second: 0 goes on right where the last capture stopped. */
  startCapture(backMs: number): void;
  stopCapture(): Promise<Utterance>;
  close(): void;
}

export interface MicHandlers {
  onFrames(rms: number[]): void;
  onLost(): void;
}

export type MicOpener = (h: MicHandlers) => Promise<Mic>;

export function micFailure(e: unknown): MicFailure {
  const name = (e as { name?: string } | null)?.name;
  return name === 'NotAllowedError' || name === 'SecurityError' || name === 'PermissionDeniedError' ? 'mic-denied' : 'mic-unavailable';
}

interface Graph {
  ctx: AudioContext;
  node: AudioWorkletNode;
}

// Without a rate the context runs at the rate of the device: Firefox refuses to connect a
// microphone to a context that runs at another one.
async function listen(stream: MediaStream, sampleRate?: number): Promise<Graph> {
  const ctx = sampleRate ? new AudioContext({ sampleRate }) : new AudioContext();
  try {
    await ctx.audioWorklet.addModule(WORKLET_URL());
    let timer: ReturnType<typeof setTimeout> | undefined;
    await Promise.race([ctx.resume(), new Promise((r) => (timer = setTimeout(r, RESUME_MS)))]);
    clearTimeout(timer);
    if (ctx.state !== 'running') throw new MicError('mic-blocked', 'audio is blocked until you interact with the app');
    const node = new AudioWorkletNode(ctx, WORKLET_NAME, { numberOfInputs: 1, numberOfOutputs: 0 });
    ctx.createMediaStreamSource(stream).connect(node);
    return { ctx, node };
  } catch (e) {
    void ctx.close().catch(() => {});
    throw e;
  }
}

export const openMic: MicOpener = async (h) => {
  const md = globalThis.navigator?.mediaDevices;
  if (!md?.getUserMedia || typeof AudioWorkletNode === 'undefined') throw new MicError('mic-unavailable', 'no microphone support');
  let stream: MediaStream;
  try {
    stream = await md.getUserMedia({ audio: { echoCancellation: true, noiseSuppression: true, autoGainControl: true, channelCount: 1 } });
  } catch (e) {
    throw new MicError(micFailure(e), errorText(e));
  }
  const clean = await echoFreeMic(md);
  if (clean) {
    stream.getTracks().forEach((t) => t.stop());
    stream = clean;
  }
  let graph: Graph;
  try {
    graph = await listen(stream, CAPTURE_RATE).catch((e) => {
      if (e instanceof MicError) throw e;
      return listen(stream);
    });
  } catch (e) {
    stream.getTracks().forEach((t) => t.stop());
    if (clean) stopEchoFree();
    throw e instanceof MicError ? e : new MicError('mic-unavailable', errorText(e));
  }
  const { ctx, node } = graph;
  ctx.onstatechange = () => {
    if (closed) return;
    if (ctx.state === 'closed') h.onLost();
    else if (ctx.state !== 'running') void ctx.resume().catch(() => {});
  };
  const rate = ctx.sampleRate;
  let chunks: Float32Array[] = [];
  const settles: ((u: Utterance) => void)[] = [];
  let missed = 0;
  let closed = false;
  node.port.onmessage = (ev: MessageEvent<{ rms?: number[]; pcm?: Float32Array; done?: boolean }>) => {
    const d = ev.data;
    if (d.rms && !closed) h.onFrames(d.rms);
    if (d.pcm?.length) chunks.push(d.pcm);
    if (d.done && missed) missed--;
    else if (d.done) {
      const pcm = concat(chunks);
      chunks = [];
      settles.shift()?.({ pcm, rate });
      if (closed && !settles.length) release();
    }
  };
  let timer: ReturnType<typeof setTimeout> | undefined;
  const release = () => {
    clearTimeout(timer);
    node.port.onmessage = null;
    const pcm = concat(chunks);
    chunks = [];
    for (const s of settles.splice(0)) s({ pcm, rate });
    node.disconnect();
    void ctx.close().catch(() => {});
  };
  const track = stream.getAudioTracks()[0];
  track?.addEventListener('ended', () => {
    if (!closed) h.onLost();
  });
  return {
    startCapture(backMs) {
      if (!settles.length) chunks = [];
      node.port.postMessage(Math.round(backMs / FRAME_MS));
    },
    stopCapture() {
      return new Promise<Utterance>((resolve) => {
        const id = setTimeout(() => {
          settles.splice(settles.indexOf(settle), 1);
          missed++;
          const pcm = concat(chunks);
          chunks = [];
          resolve({ pcm, rate });
        }, STOP_MS);
        const settle = (u: Utterance) => {
          clearTimeout(id);
          resolve(u);
        };
        settles.push(settle);
        node.port.postMessage('stop');
      });
    },
    close() {
      if (closed) return;
      closed = true;
      stream.getTracks().forEach((t) => t.stop());
      if (clean) stopEchoFree();
      if (settles.length) timer = setTimeout(release, LAST_WORDS_MS);
      else release();
    },
  };
};
