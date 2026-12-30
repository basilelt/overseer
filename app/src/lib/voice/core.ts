import { EchoGuard } from './echo';
import type { MicHandlers, Mic, MicOpener } from './mic';
import { toSpeech, type SpokenWords } from './speech-text';
import type { Stt, SttSession } from './stt';
import { INITIAL, step, type Effect, type TurnEvent, type TurnState } from './turn';
import type { Speaker } from './tts';
import { FRAME_MS, Vad } from './vad';

export interface Ticket {
  lineId: string;
  cursor: number;
  text?: string;
  queued?: boolean;
}

export class NoSession extends Error {}

export interface VoiceConfig {
  silenceMs: number;
  speak: boolean;
  lang: string;
  rate: number;
}

export interface VoiceDeps {
  open: MicOpener;
  speaker: Speaker;
  stt: () => Stt | null;
  send: (text: string) => Promise<Ticket>;
  reply: (t: Ticket, signal: AbortSignal) => Promise<string>;
  config: () => VoiceConfig;
  words: () => SpokenWords;
  onState: (s: TurnState) => void;
  now?: () => number;
  onMicWait?: (waiting: boolean) => void;
}

export const MIN_UTTERANCE_MS = 250;
export const MAX_TURN_MS = 60_000;
export const STT_TIMEOUT_MS = 20_000;
export const MIC_WAIT_MS = 400;

export const speakBudgetMs = (text: string) => 4000 + text.length * 120;

const timeout = <T>(p: Promise<T>, ms: number, fallback: T) =>
  new Promise<T>((resolve, reject) => {
    const id = setTimeout(() => resolve(fallback), ms);
    p.then(
      (v) => (clearTimeout(id), resolve(v)),
      (e) => (clearTimeout(id), reject(e)),
    );
  });

export class VoiceSession {
  state: TurnState = INITIAL;
  private mic: Mic | null = null;
  private inflight = false;
  private wanted = false;
  private opened = false;
  private late: 'mic-denied' | 'mic-unavailable' | null = null;
  private vad = new Vad();
  private echo: EchoGuard;
  private sess: SttSession | null = null;
  private early: SttSession | null = null;
  private epoch = 0;
  private frames = 0;
  private queue: TurnEvent[] = [];
  private draining = false;
  private capped = false;
  private replyCtl: AbortController | null = null;
  private waitTimer: ReturnType<typeof setTimeout> | undefined;
  private waiting = false;
  private guard: ReturnType<typeof setTimeout> | undefined;

  constructor(private d: VoiceDeps) {
    this.echo = new EchoGuard(d.now);
  }

  dispatch(e: TurnEvent) {
    this.queue.push(e);
    if (this.draining) return;
    this.draining = true;
    const before = this.state;
    try {
      for (let ev = this.queue.shift(); ev; ev = this.queue.shift()) {
        const { state, effects } = step(this.state, ev);
        this.state = state;
        for (const f of effects) this.run(f);
      }
    } finally {
      this.draining = false;
    }
    this.vad.setStrict(this.state.phase === 'speaking');
    if (this.early && this.state.phase !== 'listening') this.dropEarly();
    if (this.state !== before) this.d.onState(this.state);
  }

  private handlers: MicHandlers = {
    onFrames: (rms) => this.frame(rms),
    onLost: () => this.dispatch({ type: 'micFailed', error: 'mic-lost' }),
  };

  frame(rms: number[]) {
    this.vad.setHang(this.d.config().silenceMs);
    for (const r of rms) {
      const ev = this.vad.push(r);
      if (ev === 'pre') this.warmUp();
      else if (ev === 'drop') this.dropEarly();
      else if (ev === 'start') {
        this.frames = 0;
        this.dispatch({ type: 'speechStart' });
      } else if (ev === 'end') this.dispatch({ type: 'speechEnd' });
      else if (this.vad.speaking && ++this.frames * FRAME_MS > MAX_TURN_MS) {
        this.vad.reset(true);
        this.capped = true;
        this.dispatch({ type: 'speechEnd' });
      }
    }
  }

  private warmUp() {
    if (this.state.phase === 'off' || this.early || this.state.phase === 'hearing') return;
    this.early = this.d.stt()?.start() ?? null;
  }

  private dropEarly() {
    this.early?.cancel();
    this.early = null;
  }

  private run(f: Effect) {
    switch (f.kind) {
      case 'openMic':
        return void this.openMic();
      case 'closeMic':
        this.wanted = false;
        this.micWait(false);
        this.mic?.close();
        this.mic = null;
        this.dropEarly();
        this.vad.reset(true);
        return;
      case 'startCapture': {
        const stt = this.d.stt();
        if (!stt) {
          this.dispatch({ type: 'sttFailed', error: 'stt-unsupported' });
          return;
        }
        this.sess?.cancel();
        this.sess = this.early ?? stt.start();
        this.early = null;
        this.mic?.startCapture();
        return;
      }
      case 'finishCapture':
        return void this.finish();
      case 'discardCapture':
        this.mic?.discardCapture();
        this.sess?.cancel();
        this.sess = null;
        return;
      case 'cancelStt':
        this.late = null;
        this.dropEarly();
        this.epoch++;
        this.sess?.cancel();
        this.sess = null;
        this.replyCtl?.abort();
        return;
      case 'send':
        return void this.send(f.text);
      case 'speak': {
        const c = this.d.config();
        if (!c.speak || !this.d.speaker.supported) return queueMicrotask(() => this.dispatch({ type: 'speakEnd' }));
        this.vad.reset();
        const words = toSpeech(f.text, this.d.words());
        this.echo.begin(words);
        const end = () => {
          clearTimeout(this.guard);
          this.echo.end();
          this.dispatch({ type: 'speakEnd' });
        };
        this.guard = setTimeout(() => {
          this.d.speaker.stop();
          end();
        }, speakBudgetMs(words));
        this.d.speaker.speak(words, c.lang, c.rate, end, () => this.vad.anchorEcho());
        return;
      }
      case 'stopSpeech':
        clearTimeout(this.guard);
        this.d.speaker.stop();
        this.echo.end();
        return;
    }
  }

  private micWait(on: boolean) {
    if (!on) clearTimeout(this.waitTimer);
    if (this.waiting === on) return;
    this.waiting = on;
    this.d.onMicWait?.(on);
  }

  private async openMic() {
    this.wanted = true;
    if (this.late) {
      const error = this.late;
      this.late = null;
      return this.dispatch({ type: 'micFailed', error });
    }
    this.micWait(false);
    if (this.opened) this.waitTimer = setTimeout(() => this.micWait(true), MIC_WAIT_MS);
    else this.micWait(true);
    if (this.inflight) return;
    this.inflight = true;
    try {
      const mic = await this.d.open(this.handlers);
      this.inflight = false;
      this.micWait(false);
      this.opened = true;
      if (!this.wanted) return mic.close();
      this.mic = mic;
    } catch (e) {
      this.inflight = false;
      this.micWait(false);
      const code = (e as { code?: string }).code;
      const error = code === 'mic-denied' ? 'mic-denied' : 'mic-unavailable';
      if (!this.wanted) this.late = error;
      else this.dispatch({ type: 'micFailed', error });
    }
  }

  private async finish() {
    const sess = this.sess;
    const mic = this.mic;
    const epoch = this.epoch;
    const at = (this.d.now ?? Date.now)();
    this.sess = null;
    if (!sess || !mic) return this.dispatch({ type: 'noSpeech' });
    const u = await mic.stopCapture();
    const from = at - (u.pcm.length / u.rate) * 1000;
    const capped = this.capped;
    this.capped = false;
    if (epoch !== this.epoch) return sess.cancel();
    if (capped || (u.pcm.length / u.rate) * 1000 < MIN_UTTERANCE_MS) {
      sess.cancel();
      return this.dispatch({ type: 'noSpeech' });
    }
    try {
      const text = await timeout<string | null>(sess.finish(u), STT_TIMEOUT_MS, null);
      if (epoch !== this.epoch) return;
      if (text === null) {
        sess.cancel();
        return this.dispatch({ type: 'sttFailed', error: 'stt-offline' });
      }
      this.dispatch({ type: 'transcript', text: this.echo.filter(text, from, at) });
    } catch (e) {
      if (epoch !== this.epoch) return;
      const code = (e as { code?: string }).code;
      this.dispatch({ type: 'sttFailed', error: code === 'stt-unsupported' ? 'stt-unsupported' : 'stt-offline' });
    }
  }

  private async send(text: string) {
    const epoch = this.epoch;
    this.replyCtl?.abort();
    const ctl = (this.replyCtl = new AbortController());
    try {
      const ticket = await this.d.send(text);
      if (epoch !== this.epoch) return;
      const out = await this.d.reply(ticket, ctl.signal);
      if (!ctl.signal.aborted && epoch === this.epoch) this.dispatch({ type: 'reply', text: out });
    } catch (e) {
      if (ctl.signal.aborted || epoch !== this.epoch) return;
      this.dispatch(e instanceof NoSession ? { type: 'sendFailed', reason: 'no-session' } : { type: 'sendFailed' });
    }
  }
}
