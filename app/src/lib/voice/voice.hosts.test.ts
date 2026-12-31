import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { setClient } from '../daemon/client';
import { MockDaemon } from '../daemon/mock';
import { app } from '../state.svelte';
import type { HostTarget } from '../types';
import type { MicHandlers } from './mic';
import { QUIET, SPEECH } from './mock-rig';
import { SttError, type Utterance } from './stt';

const h = vi.hoisted(() => ({ mic: null as unknown, finish: null as unknown }));
vi.mock('./mic', () => ({
  openMic: async (on: unknown) => ((h.mic = on), { startCapture() {}, stopCapture: async () => ({ pcm: new Float32Array(16000), rate: 16000 }), close() {} }),
}));
vi.mock('./stt', async (real) => ({
  ...(await real<typeof import('./stt')>()),
  pickStt: () => ({ kind: 'endpoint', start: () => ({ finish: (u: Utterance) => (h.finish as (u: Utterance) => Promise<string>)(u), cancel() {} }) }),
}));

const { voice } = await import('./voice.svelte');
const { vstate } = await import('./voice-state.svelte');

const A: HostTarget = { kind: 'local', label: 'Local' };
const B: HostTarget = { kind: 'ssh', host: 'prod', label: 'prod' };
const OF_A = 'ln_03';
const OF_B = 'ln_09';

let gate: Promise<void> | null = null;
let refuse = false;
let sent: string[][] = [];

class TwoHosts extends MockDaemon {
  private all = this.lines;

  override async connect(...[target, onState]: Parameters<MockDaemon['connect']>) {
    onState({ phase: 'connecting', target });
    await gate;
    if (refuse) throw new Error('no route');
    this.lines = this.all.filter((l) => l.line.id === (target.kind === 'local' ? OF_A : OF_B));
    this.terms = [];
    this.tasks = [];
    onState({ phase: 'connected', target });
  }

  override async request<T>(method: string, path: string, body?: unknown): Promise<T> {
    if (path === '/v1/broadcast') sent.push((body as { lineIds: string[] }).lineIds);
    return super.request<T>(method, path, body);
  }
}

const wait = (ms = 50) => vi.advanceTimersByTimeAsync(ms);
const frames = (level: number, ms: number) => {
  for (let i = 0; i < ms / 20; i += 5) (h.mic as MicHandlers).onFrames(Array(5).fill(level));
};
const say = async () => {
  frames(SPEECH, 600);
  frames(QUIET, 1500);
  await wait();
};
const retry = async () => {
  voice.retry();
  await wait();
};
const down = () => new SttError('stt-offline', 'down');

async function reach(target: HostTarget) {
  const done = app.connect(target);
  await wait();
  await done;
  if (app.connected) app.select(app.items[0].key);
}

async function dial(target: HostTarget) {
  let open!: () => void;
  gate = new Promise((r) => (open = r));
  const done = app.connect(target);
  await wait();
  return async () => {
    open();
    await done;
    app.select(app.items[0].key);
    await wait();
  };
}

describe('voice while the computer of the window is replaced', () => {
  beforeEach(async () => {
    vi.useFakeTimers();
    sent = [];
    gate = null;
    refuse = false;
    const d = new TwoHosts({ live: false, delayMs: 0 });
    setClient(d);
    app.client = d;
    await reach(A);
    voice.start();
    await wait(150);
    frames(QUIET, 1000);
  });

  afterEach(async () => {
    voice.dismissError();
    voice.stop();
    await app.disconnect();
    vi.useRealTimers();
  });

  it('never sends to the new computer what was said to the session still on screen while it is dialed', async () => {
    let answer!: (s: string) => void;
    h.finish = () => new Promise((r) => (answer = r));
    const arrive = await dial(B);
    await say();
    await arrive();
    answer('delete the old branch');
    await wait();
    expect(vstate).toMatchObject({ kept: 1, error: 'other-host' });
    await retry();
    expect(sent.flat()).not.toContain(OF_B);
    expect(vstate).toMatchObject({ kept: 1, error: 'other-host' });
  });

  it('still knows it when another sound was heard while the new one was dialed', async () => {
    const fail: ((e: Error) => void)[] = [];
    h.finish = () => new Promise((_, r) => fail.push(r));
    await say();
    const arrive = await dial(B);
    await say();
    await arrive();
    while (fail.length) {
      fail.shift()!(down());
      await wait();
    }
    h.finish = async () => 'delete the old branch';
    await retry();
    await retry();
    expect(sent.flat()).not.toContain(OF_B);
    expect(vstate.error).toBe('other-host');
  });

  it('sends it on Retry when the new computer could not be reached', async () => {
    refuse = true;
    await reach(B);
    h.finish = async () => Promise.reject(down());
    await say();
    refuse = false;
    await reach(A);
    h.finish = async () => 'delete the old branch';
    await retry();
    expect(sent).toEqual([[OF_A]]);
    expect(vstate).toMatchObject({ kept: 0, error: null });
  });
});
