import { CAPTURE_RATE, type Utterance } from './stt';
import { concat } from './wav';
import { WORKLET_NAME, WORKLET_SOURCE } from './worklet';

export type MicFailure = 'mic-denied' | 'mic-unavailable';

export class MicError extends Error {
  constructor(
    readonly code: MicFailure,
    message: string,
  ) {
    super(message);
  }
}

export interface Mic {
  startCapture(): void;
  stopCapture(): Promise<Utterance>;
  discardCapture(): void;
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

export const openMic: MicOpener = async (h) => {
  const md = globalThis.navigator?.mediaDevices;
  if (!md?.getUserMedia || typeof AudioWorkletNode === 'undefined') throw new MicError('mic-unavailable', 'no microphone support');
  let stream: MediaStream;
  try {
    stream = await md.getUserMedia({ audio: { echoCancellation: true, noiseSuppression: true, autoGainControl: true, channelCount: 1 } });
  } catch (e) {
    throw new MicError(micFailure(e), String((e as Error)?.message ?? e));
  }
  let ctx: AudioContext | null = null;
  let url = '';
  try {
    ctx = new AudioContext({ sampleRate: CAPTURE_RATE });
    url = URL.createObjectURL(new Blob([WORKLET_SOURCE], { type: 'text/javascript' }));
    await ctx.audioWorklet.addModule(url);
    URL.revokeObjectURL(url);
    url = '';
    await ctx.resume();
    if (ctx.state !== 'running') throw new Error('audio is blocked until you interact with the app');
  } catch (e) {
    if (url) URL.revokeObjectURL(url);
    stream.getTracks().forEach((t) => t.stop());
    void ctx?.close().catch(() => {});
    throw new MicError('mic-unavailable', String((e as Error)?.message ?? e));
  }
  let node: AudioWorkletNode;
  try {
    node = new AudioWorkletNode(ctx, WORKLET_NAME, { numberOfInputs: 1, numberOfOutputs: 0 });
    ctx.createMediaStreamSource(stream).connect(node);
  } catch (e) {
    stream.getTracks().forEach((t) => t.stop());
    void ctx.close().catch(() => {});
    throw new MicError('mic-unavailable', String((e as Error)?.message ?? e));
  }
  ctx.onstatechange = () => {
    if (closed) return;
    if (ctx.state === 'closed') h.onLost();
    else if (ctx.state !== 'running') void ctx.resume().catch(() => {});
  };
  const rate = ctx.sampleRate;
  let chunks: Float32Array[] = [];
  let settle: ((u: Utterance) => void) | null = null;
  let closed = false;
  node.port.onmessage = (ev: MessageEvent<{ rms?: number[]; pcm?: Float32Array; done?: boolean }>) => {
    const d = ev.data;
    if (d.rms) h.onFrames(d.rms);
    if (d.pcm?.length) chunks.push(d.pcm);
    if (d.done) {
      const s = settle;
      settle = null;
      const pcm = concat(chunks);
      chunks = [];
      s?.({ pcm, rate });
    }
  };
  const track = stream.getAudioTracks()[0];
  track?.addEventListener('ended', () => {
    if (!closed) h.onLost();
  });
  return {
    startCapture() {
      chunks = [];
      node.port.postMessage('start');
    },
    stopCapture() {
      return new Promise<Utterance>((resolve) => {
        settle = resolve;
        node.port.postMessage('stop');
      });
    },
    discardCapture() {
      settle = null;
      chunks = [];
      node.port.postMessage('stop');
    },
    close() {
      closed = true;
      node.port.onmessage = null;
      const s = settle;
      settle = null;
      s?.({ pcm: new Float32Array(0), rate });
      stream.getTracks().forEach((t) => t.stop());
      node.disconnect();
      void ctx.close().catch(() => {});
    },
  };
};
