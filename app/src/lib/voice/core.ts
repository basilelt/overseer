import { EchoGuard, silly } from './echo';
import type { MicHandlers, Mic, MicOpener } from './mic';
import { toSpeech, type SpokenWords } from './speech-text';
import type { Stt, SttError, SttSession, Utterance } from './stt';
import { INITIAL, step, type SttFailure, type Effect, type TurnEvent, type TurnState } from './turn';
import type { Speaker } from './tts';
import { FRAME_MS, Vad } from './vad';

export interface Ticket {
  lineId: string;
  cursor: number;
  text?: string;
  queued?: boolean;
}

export interface Reply {
  id: string;
  text: string;
}

interface Job {
  to: string | null;
  text?: string;
  sound?: Utterance;
  draft?: boolean;
  /** Its session was closed: only the user can say where it goes. */
  gone?: boolean;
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
  target: () => string | null;
  send: (text: string, to: string) => Promise<Ticket>;
  reply: (t: Ticket, signal: AbortSignal, more: (r: Reply) => void) => Promise<Reply | null>;
  /** Puts the text in the message box of the session; false when that session is gone. */
  draft: (text: string, to: string, tell: boolean) => boolean;
  config: () => VoiceConfig;
  words: () => SpokenWords;
  onState: (s: TurnState) => void;
  now?: () => number;
  onMicWait?: (waiting: boolean) => void;
}

export const MIN_UTTERANCE_MS = 250;
export const SPLIT_MS = 60_000;
export const SPLIT_FROM_MS = 45_000;
export const SPLIT_GAP_MS = 200;
export const MAX_TURN_MS = 600_000;
export const MAX_KEPT_MS = 300_000;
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

class Lost extends Error {
  constructor(
    readonly code: 'stt-unsupported' | 'stt-offline',
    readonly sound: Utterance,
    readonly partial = '',
  ) {
    super(code);
  }
}

export class VoiceSession {
  state: TurnState = INITIAL;
  private mic: Mic | null = null;
  private inflight = false;
  private wanted = false;
  private opened = false;
  private late: 'mic-denied' | 'mic-unavailable' | 'mic-blocked' | null = null;
  private vad = new Vad();
  private echo: EchoGuard;
  private sess: SttSession | null = null;
  private early: SttSession | null = null;
  private stt: Stt | null = null;
  private to: string | null = null;
  private frames = 0;
  private split = 0;
  private heardAt = 0;
  private chain: Promise<void> = Promise.resolve();
  private outbox: Promise<unknown> = Promise.resolve();
  private kept: Job[] = [];
  private told = new Set<string>();
  private queue: TurnEvent[] = [];
  private draining = false;
  private waits = new Set<AbortController>();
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
      if (this.vad.speaking) this.frames++;
      if (ev === 'pre') this.warmUp();
      else if (ev === 'drop') this.dropEarly();
      else if (ev === 'start') {
        this.frames = 0;
        this.split = 0;
        this.heardAt = this.now() - this.vad.startMs;
        this.dispatch({ type: 'speechStart' });
      } else if (ev === 'end') this.dispatch({ type: 'speechEnd' });
      else if (this.vad.speaking) this.long();
    }
  }

  private long() {
    const ms = this.frames * FRAME_MS;
    if (ms >= MAX_TURN_MS) {
      this.vad.reset(true);
      return this.dispatch({ type: 'speechEnd' });
    }
    const part = ms - this.split;
    if (this.state.phase !== 'hearing' || this.stt?.kind !== 'endpoint' || (part < SPLIT_MS && (part < SPLIT_FROM_MS || this.vad.gapMs < SPLIT_GAP_MS))) return;
    this.split = ms;
    this.dispatch({ type: 'speechSplit' });
  }

  private now(): number {
    return (this.d.now ?? Date.now)();
  }

  private warmUp() {
    if (this.state.phase === 'off' || this.early || this.state.phase === 'hearing') return;
    this.stt = this.d.stt();
    this.early = this.stt?.start() ?? null;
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
        if (!this.early) this.stt = this.d.stt();
        if (!this.stt) return this.dispatch({ type: 'sttFailed', error: 'stt-unsupported' });
        if (!f.more) this.to = this.d.target();
        this.sess = this.early ?? this.stt.start();
        this.early = null;
        this.mic?.startCapture();
        return;
      }
      case 'finishCapture':
        return this.finish(!!f.draft);
      case 'stopWaiting':
        this.late = null;
        this.dropEarly();
        for (const w of this.waits) w.abort();
        this.waits.clear();
        return;
      case 'dropKept':
        this.kept = [];
        return;
      case 'send':
        return void this.send(f.text, f.to);
      case 'draft':
        return this.draft(f.text, f.to, true);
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
        this.d.speaker.speak(words, c.lang, c.rate, end, () => {
          this.echo.started();
          this.vad.anchorEcho();
        });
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
    if (!this.d.stt()) return this.dispatch({ type: 'sttFailed', error: 'stt-unsupported' });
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
      const error = code === 'mic-denied' || code === 'mic-blocked' ? code : 'mic-unavailable';
      if (!this.wanted) this.late = error;
      else this.dispatch({ type: 'micFailed', error });
    }
  }

  private finish(draft: boolean) {
    const { sess, mic, stt, to } = this;
    this.sess = null;
    if (!sess || !mic || !stt) return this.dispatch({ type: 'noSpeech' });
    const heard = { from: this.heardAt, after: Math.max(0, this.frames * FRAME_MS - this.vad.gapMs) };
    const split = this.split > 0;
    const got = mic.stopCapture().then(async (sound) => {
      const ms = (sound.pcm.length / sound.rate) * 1000;
      if (ms < MIN_UTTERANCE_MS) {
        sess.cancel();
        return { sound, text: '' };
      }
      return { sound, text: await this.transcribe(sess, sound) };
    });
    got.catch(() => {});
    this.chain = this.chain.then(async () => {
      try {
        const { text } = await got;
        if (this.kept.length) await this.deliverKept(false);
        const { text: own, ignored } = this.echo.judge(text, heard);
        const noise = split && silly(text) && this.state.phase === 'hearing';
        if (noise) this.vad.reset(true);
        this.dispatch(ignored ? { type: 'ignored', text: ignored, to } : { type: 'transcript', text: own, to, draft });
        if (noise) this.dispatch({ type: 'speechEnd' });
      } catch (e) {
        this.failed(e, stt, (e as Lost).sound, to, draft);
      }
    });
  }

  private async transcribe(sess: SttSession, sound: Utterance): Promise<string> {
    const ms = (sound.pcm.length / sound.rate) * 1000;
    try {
      const text = await timeout<string | null>(sess.finish(sound), STT_TIMEOUT_MS + ms, null);
      if (text !== null) return text;
      sess.cancel();
      throw new Lost('stt-offline', sound);
    } catch (e) {
      throw e instanceof Lost ? e : new Lost((e as SttError).code === 'stt-unsupported' ? 'stt-unsupported' : 'stt-offline', sound, (e as SttError).partial);
    }
  }

  private failed(e: unknown, stt: Stt, sound: Utterance | undefined, to: string | null, draft: boolean) {
    const { code, partial } = e as Lost;
    if (stt.kind === 'endpoint' && sound) {
      this.keep({ to, sound, draft });
      return this.dispatch({ type: 'sttFailed', error: code });
    }
    if (partial) this.draft(partial, to, false);
    this.dispatch({ type: 'sttFailed', error: code === 'stt-unsupported' ? code : partial ? 'stt-partial' : 'stt-lost' });
  }

  private keep(job: Job) {
    this.kept.push(job);
    this.dispatch({ type: 'kept', n: this.kept.length });
    const ms = this.kept.reduce((n, j) => n + (j.sound ? (j.sound.pcm.length / j.sound.rate) * 1000 : 0), 0);
    if (ms > MAX_KEPT_MS) this.dispatch({ type: 'mute' });
  }

  private async deliverKept(asked: boolean): Promise<SttFailure | 'no-session' | null> {
    let failure: SttFailure | 'no-session' | null = null;
    const jobs = this.kept;
    this.kept = [];
    const left: Job[] = [];
    for (const job of jobs) {
      if (job.gone && !asked) {
        left.push(job);
        continue;
      }
      try {
        const to = job.to ?? this.d.target();
        if (job.text !== undefined) {
          if (!to) (left.push(job), (failure = 'no-session'));
          else this.settleKept(job.text, to, job.draft);
          continue;
        }
        const stt = this.d.stt();
        if (stt?.kind !== 'endpoint') {
          left.push(job);
          failure = 'stt-unsupported';
          continue;
        }
        this.settleKept(await this.transcribe(stt.start(), job.sound!), to, job.draft);
      } catch (e) {
        left.push(job);
        failure = (e as Lost).code ?? 'stt-offline';
      }
    }
    this.kept = [...left, ...this.kept];
    this.dispatch({ type: 'kept', n: this.kept.length });
    return failure;
  }

  private settleKept(text: string, to: string | null, draft = false) {
    this.dispatch({ type: 'recovered', text, to, draft });
  }

  /** Tries again what could not be transcribed or had no session to go to. */
  retry() {
    if (!this.kept.length) return;
    this.dispatch({ type: 'retry' });
    this.chain = this.chain.then(async () => {
      const error = await this.deliverKept(true);
      this.dispatch(error ? { type: 'sttFailed', error } : { type: 'noSpeech' });
    });
  }

  private draft(text: string, to: string | null, tell: boolean) {
    if (to && this.d.draft(text, to, tell)) return;
    this.keep({ to: null, text, draft: true, gone: !!to });
    this.dispatch({ type: 'noSession' });
  }

  private async send(text: string, to: string | null) {
    const ctl = new AbortController();
    this.waits.add(ctl);
    const read = (r: Reply | null, more: boolean) => {
      if (ctl.signal.aborted) return;
      const key = r && `${to} ${r.id} ${r.text}`;
      const fresh = key && !this.told.has(key);
      if (fresh) this.told.add(key);
      if (fresh || !more) this.dispatch({ type: 'reply', text: fresh ? r.text : '', more });
    };
    try {
      if (!to) throw new NoSession('no session selected');
      const post = () => this.d.send(text, to);
      const sent = this.outbox.then(post, post);
      this.outbox = sent;
      const ticket = await sent;
      if (ctl.signal.aborted) return;
      read(await this.d.reply(ticket, ctl.signal, (r) => read(r, true)), false);
    } catch (e) {
      const gone = e instanceof NoSession;
      const kept = gone || !this.d.draft(text, to!, false);
      if (kept) this.keep({ to: null, text, gone: !!to });
      this.dispatch(kept ? { type: 'sendFailed', reason: 'no-session' } : { type: 'sendFailed' });
    } finally {
      this.waits.delete(ctl);
      if (!this.waits.size) this.told.clear();
    }
  }
}
