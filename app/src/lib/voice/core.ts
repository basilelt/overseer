import { cutsIn, EchoGuard, OPENING_MS, silly, type Over } from './echo';
import type { KeptStore } from './kept-store';
import type { MicHandlers, Mic, MicOpener } from './mic';
import { toSpeech, type SpokenWords } from './speech-text';
import type { Stt, SttError, SttSession, Utterance } from './stt';
import { INITIAL, step, type Effect, type SttFailure, type TurnEvent, type TurnState, type Unsent } from './turn';
import { errorText } from '../error-text';
import type { Speaker } from './tts';
import { FRAME_MS, Vad, type HeardBack } from './vad';

export interface Ticket {
  lineId: string;
  cursor: number;
  /** When the last entry before the message was written, on the clock of the transcript. */
  last?: number;
  lastId?: string;
  text?: string;
  queued?: boolean;
}

export interface Reply {
  id: string;
  text: string;
}

export interface Job {
  /** Given by the store that keeps it across a reload. */
  id?: string;
  to: string | null;
  text?: string;
  sound?: Utterance;
  draft?: boolean;
  /** The reply that played when it was recorded. */
  over?: Over;
  /** The computer its session runs on. */
  host?: string;
  /** Sounded like the reply: the user decides whether to send it. */
  echo?: boolean;
  /** The session it was for, which could not take it: only the user can send it again. */
  gone?: string;
}

export class NoSession extends Error {}
class Unsure extends Error {}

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
  send: (text: string, to: string, signal: AbortSignal) => Promise<Ticket>;
  reply: (t: Ticket, signal: AbortSignal, more: (r: Reply) => void) => Promise<Reply | null>;
  /** Puts the text in the message box of the session; false when that session is gone or has none. */
  draft: (text: string, to: string, tell: boolean) => boolean;
  /** The computer whose sessions are on screen, once known. */
  host?: () => string | undefined;
  /** Whether the session is open. */
  takes?: (to: string) => boolean;
  saved?: KeptStore;
  /** Keeps how the speakers were heard for the next time. */
  heardBack?: { load(): HeardBack | null; save(h: HeardBack): void };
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
export const SEND_TIMEOUT_MS = 60_000;
export const BACK_MS = 320;
export const BACK_OVER_REPLY_MS = 1000;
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
  private outbox = new Map<string, Promise<unknown>>();
  private turn = 0;
  private back = BACK_MS;
  private kept: Job[] = [];
  private drops = 0;
  private told = new Map<string, string>();
  private queue: TurnEvent[] = [];
  private draining = false;
  private waits = new Set<AbortController>();
  private waitTimer: ReturnType<typeof setTimeout> | undefined;
  private waiting = false;
  private guard: ReturnType<typeof setTimeout> | undefined;

  constructor(private d: VoiceDeps) {
    this.echo = new EchoGuard(d.now);
    const heard = d.heardBack?.load();
    if (heard) this.vad.heardBack = heard;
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
        for (const f of effects) this.attempt(f);
      }
    } finally {
      this.draining = false;
    }
    this.listened(() => this.vad.setStrict(this.state.phase === 'speaking'));
    if (this.early && this.state.phase !== 'listening') this.dropEarly();
    if (this.state !== before) this.d.onState(this.state);
  }

  /** Where each session spoken to runs: the user can look at another computer by the time its words are sent. */
  private hosts = new Map<string, string>();

  /** The session on screen. */
  private target(): string | null {
    const to = this.d.target();
    const host = this.d.host?.();
    if (to && host) this.hosts.set(to, host);
    return to;
  }

  private away({ host, to, gone }: Pick<Job, 'host' | 'to' | 'gone'>): boolean {
    const now = this.d.host?.();
    const id = to ?? gone;
    return !!host && !!now && host !== now && !(id && this.d.takes?.(id));
  }

  /** Why words for this session are kept. */
  private unsent(to: string | null | undefined): Unsent {
    return !to ? 'no-session' : this.away({ to, host: this.hosts.get(to) }) ? 'other-host' : 'not-sent';
  }

  /** Saves how the speakers were heard once a reply is over. */
  private listened<T>(f: () => T): T {
    const over = this.vad.guarded;
    const out = f();
    if (over && !this.vad.guarded) this.d.heardBack?.save(this.vad.heardBack);
    return out;
  }

  private handlers: MicHandlers = {
    onFrames: (rms) => this.frame(rms),
    onLost: () => this.dispatch({ type: 'micFailed', error: 'mic-lost' }),
  };

  frame(rms: number[]) {
    this.vad.setHang(this.d.config().silenceMs);
    for (const r of rms) {
      const ev = this.listened(() => this.vad.push(r));
      if (this.vad.speaking) this.frames++;
      if (ev === 'pre') this.warmUp();
      else if (ev === 'drop') this.dropEarly();
      else if (ev === 'start') {
        this.frames = 0;
        this.split = 0;
        this.turn++;
        this.back = this.vad.guarded ? BACK_OVER_REPLY_MS : BACK_MS;
        this.heardAt = this.now() - this.vad.startMs;
        this.dispatch({ type: 'speechStart' });
      } else if (ev === 'end') this.dispatch({ type: 'speechEnd' });
      else if (this.vad.speaking) this.long();
    }
  }

  private long() {
    const ms = this.frames * FRAME_MS;
    if (ms >= MAX_TURN_MS) {
      this.vad.relearn();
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

  private attempt(f: Effect) {
    try {
      this.run(f);
    } catch (e) {
      console.error('voice:', f.kind, errorText(e));
    }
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
        this.d.heardBack?.save(this.vad.heardBack);
        return;
      case 'startCapture': {
        if (!this.early) this.stt = this.d.stt();
        if (!this.stt) return this.dispatch({ type: 'sttFailed', error: 'stt-unsupported' });
        if (!f.more) this.to = this.target();
        this.sess = this.early ?? this.stt.start();
        this.early = null;
        this.mic?.startCapture(f.more ? 0 : this.back);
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
        this.d.saved?.drop(this.kept);
        this.kept = [];
        this.drops++;
        return;
      case 'send':
        return void this.send(f.text, f.to);
      case 'draft':
        return void this.draft(f.text, f.to, true, f.echo);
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
        try {
          this.d.speaker.speak(words, c.lang, c.rate, end, () => {
            this.echo.started();
            this.vad.anchorEcho();
          });
        } catch {
          end();
        }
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
    const over = this.echo.over(heard);
    const split = this.split > 0;
    const { turn } = this;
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
        if (this.kept.length && (await this.deliverKept(false)) === 'other-host') this.dispatch({ type: 'unsent', error: 'other-host' });
        const { text: own, ignored } = EchoGuard.judge(over, text);
        if (own && (heard.after > OPENING_MS || cutsIn(own))) {
          this.vad.wasUser();
          this.d.heardBack?.save(this.vad.heardBack);
        }
        const noise = split && silly(text) && turn === this.turn && this.state.phase === 'hearing';
        if (noise) this.vad.relearn();
        this.dispatch(ignored ? { type: 'ignored', text: ignored, to } : { type: 'transcript', text: own, to, draft });
        if (noise) this.dispatch({ type: 'speechEnd' });
      } catch (e) {
        this.failed(e, stt, (e as Lost).sound, to, draft, over);
      }
    });
  }

  private async transcribe(sess: SttSession, sound: Utterance): Promise<string> {
    const ms = (sound.pcm.length / sound.rate) * 1000;
    try {
      const text = await timeout<string | null>(sess.finish(sound), STT_TIMEOUT_MS + ms, null);
      if (text !== null) return text;
      const partial = sess.heard?.();
      sess.cancel();
      throw new Lost('stt-offline', sound, partial);
    } catch (e) {
      throw e instanceof Lost ? e : new Lost((e as SttError).code === 'stt-unsupported' ? 'stt-unsupported' : 'stt-offline', sound, (e as SttError).partial);
    }
  }

  private failed(e: unknown, stt: Stt, sound: Utterance | undefined, to: string | null, draft: boolean, over: Over) {
    const { code, partial } = e as Lost;
    if (stt.kind === 'endpoint' && sound) {
      this.keep({ to, sound, draft, over });
      return this.dispatch({ type: 'sttFailed', error: code });
    }
    const drafted = !partial || this.draft(partial, to, false, !!EchoGuard.judge(over, partial).ignored);
    if (!drafted) return this.dispatch({ type: 'noSpeech' });
    this.dispatch({ type: 'sttFailed', error: code === 'stt-unsupported' ? code : partial ? 'stt-partial' : 'stt-lost' });
  }

  private keep(job: Job) {
    const to = job.to ?? job.gone;
    if (to) job.host = this.hosts.get(to);
    this.d.saved?.save(job);
    this.kept.push(job);
    this.dispatch({ type: 'kept', n: this.kept.length });
    const ms = this.kept.reduce((n, j) => n + (j.sound ? (j.sound.pcm.length / j.sound.rate) * 1000 : 0), 0);
    if (ms > MAX_KEPT_MS) this.dispatch({ type: 'mute' });
  }

  private async deliverKept(asked: boolean): Promise<SttFailure | Unsent | null> {
    let failure: SttFailure | Unsent | null = null;
    const drops = this.drops;
    const jobs = this.kept;
    this.kept = [];
    const left: Job[] = [];
    for (const job of jobs) {
      if (this.away(job)) {
        left.push(job);
        failure = 'other-host';
        continue;
      }
      if (job.gone && !asked) {
        left.push(job);
        continue;
      }
      const free = this.d.saved ? await this.d.saved.claim(job) : () => {};
      if (!free) continue;
      let done = true;
      const leave = () => ((done = false), left.push(job));
      try {
        if (this.drops !== drops) continue;
        if (this.away(job)) {
          leave();
          failure = 'other-host';
          continue;
        }
        const to = job.to ?? (job.gone && this.d.takes?.(job.gone) ? job.gone : job.host && !this.d.host?.() ? null : this.target());
        if (job.text !== undefined) {
          if (!to) (leave(), (failure = 'no-session'));
          else if (job.echo) this.dispatch({ type: 'ignored', text: job.text, to, late: true });
          else this.dispatch({ type: 'recovered', text: job.text, to, draft: job.draft && !asked, send: asked });
          continue;
        }
        const stt = this.d.stt();
        if (stt?.kind !== 'endpoint') {
          leave();
          failure = 'stt-offline';
          continue;
        }
        const text = await this.transcribe(stt.start(), job.sound!);
        if (this.drops !== drops) continue;
        const { text: own, ignored } = job.over ? EchoGuard.judge(job.over, text) : { text, ignored: '' };
        if (ignored) this.dispatch({ type: 'ignored', text: ignored, to, late: true });
        else this.dispatch({ type: 'recovered', text: own, to, draft: job.draft, send: asked && !job.draft });
      } catch (e) {
        leave();
        failure = (e as Lost).code ?? 'stt-offline';
      } finally {
        free(done || this.drops !== drops);
      }
    }
    if (this.drops === drops) this.kept = [...left, ...this.kept];
    else this.d.saved?.drop(left);
    this.dispatch({ type: 'kept', n: this.kept.length });
    return this.kept.length ? failure : null;
  }

  /** Takes back what was kept before a reload. */
  restore(jobs: Job[]) {
    if (!jobs.length) return;
    for (const { to, gone, host } of jobs) if (host) this.hosts.set((to ?? gone)!, host);
    this.kept = [...jobs, ...this.kept];
    this.dispatch({ type: 'kept', n: this.kept.length });
    const { sound, gone } = jobs[0];
    this.dispatch({ type: 'unsent', error: this.away(jobs[0]) ? 'other-host' : sound ? 'stt-offline' : this.unsent(gone) });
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

  private put(text: string, to: string, tell: boolean): boolean {
    try {
      return this.d.draft(text, to, tell);
    } catch {
      return false;
    }
  }

  private draft(text: string, to: string | null, tell: boolean, echo?: boolean): boolean {
    if (to && this.put(text, to, tell)) return true;
    this.keep({ to: null, text, draft: true, echo, gone: to ?? undefined });
    this.dispatch({ type: 'unsent', error: this.unsent(to) });
    return false;
  }

  private async send(text: string, to: string | null) {
    const ctl = new AbortController();
    this.waits.add(ctl);
    const ticket = await this.post(text, to);
    if (ticket && !ctl.signal.aborted && this.state.phase !== 'off') {
      const reply = await this.d.reply(ticket, ctl.signal, (r) => this.read(ctl, to, r, true)).catch(() => null);
      this.read(ctl, to, reply, false);
    }
    this.waits.delete(ctl);
    if (!this.waits.size) this.told.clear();
  }

  private async post(text: string, to: string | null): Promise<Ticket | null> {
    try {
      if (!to) throw new NoSession('no session selected');
      const post = async () => {
        const late = new AbortController();
        const ticket = await timeout<Ticket | null>(this.d.send(text, to, late.signal), SEND_TIMEOUT_MS, null);
        if (ticket) return ticket;
        late.abort();
        throw new Unsure('the session did not answer');
      };
      const before = this.outbox.get(to) ?? Promise.resolve();
      const sent = before.then(post, post);
      this.outbox.set(to, sent);
      return await sent;
    } catch (e) {
      const drafted = !!to && !(e instanceof NoSession) && this.put(text, to, false);
      if (!drafted) this.keep({ to: null, text, gone: to ?? undefined });
      this.dispatch({ type: 'sendFailed', reason: !drafted ? this.unsent(to) : e instanceof Unsure ? 'send-unsure' : undefined });
      return null;
    }
  }

  private read(ctl: AbortController, to: string | null, r: Reply | null, more: boolean) {
    if (ctl.signal.aborted) return;
    const key = `${to} ${r?.id}`;
    const before = this.told.get(key) ?? '';
    if (r) this.told.set(key, r.text);
    const text = !r || r.text === before ? '' : before && r.text.startsWith(before) ? r.text.slice(before.length) : r.text;
    if (text || !more) this.dispatch({ type: 'reply', text, more });
  }
}
