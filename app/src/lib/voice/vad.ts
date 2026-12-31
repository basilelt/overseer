export const FRAME_MS = 20;
export const WARM_FRAMES = 25;
export const LOW_FRAMES = 100;
export const ECHO_LAG = 10;
/** Later in a reply a sound has this long to turn out to be a voice before it is taken for the echo. */
export const ECHO_DOUBT = 40;
/** What a pause between two syllables takes off the sound heard so far. */
const DIP = 0.5;
export const ECHO_GRACE = 25;
export const ECHO_JUMP = 1.8;
/** The same while the first reply is still teaching how loud the speakers come back. */
export const FIRST_JUMP = 2.5;
/** Speakers sound through most of a reply; a cough or a word over headphones does not. */
export const LOUD_SHARE = 0.2;
export const ECHO_ONSET = 75;
export const ECHO_TAIL = 30;
/** Speakers are heard this soon after an engine says it starts to speak. */
export const ECHO_DUE = 65;
const SOUND = 3;

export interface VadOptions {
  minRms: number;
  onRatio: number;
  offRatio: number;
  startFrames: number;
  hangMs: number;
  strictRatio: number;
  strictFrames: number;
  echoRatio: number;
  echoDecay: number;
  preFrames: number;
}

export const VAD_DEFAULTS: VadOptions = {
  minRms: 0.012,
  onRatio: 3,
  offRatio: 1.8,
  startFrames: 6,
  hangMs: 900,
  strictRatio: 1.6,
  strictFrames: 14,
  echoRatio: 1.7,
  echoDecay: 0.995,
  preFrames: 2,
};

export interface HeardBack {
  silent: boolean;
  known: number;
}

export type VadEvent = 'start' | 'end' | 'pre' | 'drop' | null;

export class Vad {
  private o: VadOptions;
  private floor = 0.004;
  private run = 0;
  private quiet = 0;
  private lastGap = 0;
  private on = false;
  private strict = false;
  private warm = 0;
  private echo = 0;
  private base = 0;
  private lagged: number[] = [];
  private age = 0;
  private pre = false;
  private tail = 0;
  /** The last reply was not heard back at all: headphones, or an engine that cancels the echo. */
  private silent = false;
  /** How loud the last reply was heard back: only trusted for the start of the next one, it may hold a voice. */
  private known = 0;
  /** The engine said when the reply started, and nothing was heard since. */
  private due = false;
  private sound = 0;
  /** The same for a sound too low to be a voice, which can still be the speakers. */
  private faint = 0;
  /** When the reply was first heard, in frames since it started. */
  private came = 0;
  private before: [boolean, number] | null = null;
  private peak = 0;
  private loud = 0;
  private loudRun = 0;
  private longest = 0;
  private smooth = 0;
  private low = Infinity;
  private lowBefore = Infinity;
  private lowAge = 0;

  constructor(opts: Partial<VadOptions> = {}) {
    this.o = { ...VAD_DEFAULTS, ...opts };
  }

  get speaking(): boolean {
    return this.on;
  }

  get noiseFloor(): number {
    return this.floor;
  }

  get echoLevel(): number {
    return this.echo;
  }

  /** Silence since the last sound of this turn, or the pause that ended it. */
  get gapMs(): number {
    return this.on ? this.quiet : this.lastGap;
  }

  /** How long a sound lasts before it counts as speech. */
  get startMs(): number {
    return (this.strict ? this.o.strictFrames : this.o.startFrames) * FRAME_MS;
  }

  /** A reply is playing or has just ended, so a voice takes longer to be told from it. */
  get guarded(): boolean {
    return this.strict;
  }

  setStrict(strict: boolean) {
    if (strict) {
      this.tail = 0;
      if (!this.strict) this.enter();
      return;
    }
    if (!this.strict) return;
    if (this.tail > 0) return;
    if (!this.on && this.echo > 0) this.tail = ECHO_TAIL;
    else this.leave();
  }

  private enter() {
    this.due = false;
    this.sound = 0;
    this.faint = 0;
    this.came = 0;
    this.strict = true;
    this.echo = 0;
    this.peak = 0;
    this.loud = 0;
    this.loudRun = 0;
    this.longest = 0;
    this.base = this.floor;
    this.lagged = [];
    this.age = 0;
    this.pre = false;
    if (!this.on) this.run = 0;
  }

  private leave() {
    this.tail = 0;
    if (this.strict && !this.on && this.age >= ECHO_GRACE) this.silent = this.longest < this.o.strictFrames && this.loud < Math.max(this.o.strictFrames, this.age * LOUD_SHARE);
    if (this.strict && this.age) this.known = this.peak;
    this.strict = false;
    this.echo = 0;
    this.base = this.floor;
    this.lagged = [];
    this.age = 0;
    this.pre = false;
    if (!this.on) this.run = 0;
  }

  anchorEcho() {
    if (!this.strict) return;
    this.echo = 0;
    this.base = this.floor;
    this.lagged = [];
    this.age = 0;
    this.pre = false;
    if (!this.on) this.run = 0;
    this.due = !this.known;
    // A voice that was there before the reply is not its echo.
    if (this.due && this.sound >= this.o.strictFrames) this.silent = true;
    this.sound = 0;
    this.faint = 0;
    this.came = 0;
  }

  /** The sound that cut the reply was a person, not the reply coming out of speakers just plugged in. */
  wasUser() {
    if (this.before) [this.silent, this.known] = this.before;
    this.before = null;
  }

  /** What the last reply sounded like, for the first one after a reload. */
  get heardBack(): HeardBack {
    return { silent: this.silent, known: this.known };
  }

  set heardBack({ silent, known }: HeardBack) {
    this.silent = silent;
    this.known = known;
  }

  setHang(ms: number) {
    this.o.hangMs = ms;
  }

  reset(recalibrate = false) {
    this.run = 0;
    this.quiet = 0;
    this.on = false;
    this.pre = false;
    if (recalibrate) {
      this.warm = 0;
      this.leave();
    }
  }

  /** Takes the quietest moments of the last seconds for the background, without listening to it again. */
  relearn() {
    const low = Math.min(this.low, this.lowBefore);
    if (low < Infinity) this.floor = Math.max(this.floor, low);
    this.reset();
    this.leave();
  }

  private listen(rms: number) {
    this.smooth += (rms - this.smooth) * 0.3;
    if (++this.lowAge > LOW_FRAMES) {
      this.lowBefore = this.low;
      this.low = Infinity;
      this.lowAge = 1;
    }
    this.low = Math.min(this.low, this.smooth);
  }

  /** The start of the reply, counted from its first sound while nothing tells how late or loud the speakers are heard. */
  private get onset(): boolean {
    return this.age - (this.known || this.came > ECHO_DUE ? 0 : this.came) < ECHO_ONSET;
  }

  push(rms: number): VadEvent {
    this.listen(rms);
    const tailing = this.tail > 0;
    if (tailing && --this.tail === 0) this.leave();
    const k = this.strict && !this.silent ? this.o.strictRatio : 1;
    if (tailing && this.tail > 0 && !this.on) {
      this.echo *= this.o.echoDecay;
    } else if (this.strict && !this.on) {
      this.lagged.push(rms);
      this.peak = Math.max(this.peak, rms);
      this.loudRun = rms >= this.o.minRms ? this.loudRun + 1 : 0;
      if (this.loudRun) this.loud++;
      this.longest = Math.max(this.longest, this.loudRun);
      this.age++;
      this.sound = rms >= Math.max(this.o.minRms, this.base * this.o.onRatio) ? this.sound + 1 : 0;
      this.faint = rms >= this.base * this.o.onRatio ? this.faint + 1 : 0;
      if (this.faint >= SOUND) this.due = false;
      if (this.sound >= SOUND) this.came ||= this.age;
      if (this.due && this.age >= ECHO_DUE) this.silent = true;
      this.echo *= this.o.echoDecay;
      const { onset } = this;
      const jump = onset && !this.known ? FIRST_JUMP : ECHO_JUMP;
      if (this.lagged.length > (onset ? ECHO_LAG : ECHO_DOUBT)) {
        const v = this.lagged.shift()!;
        if (!this.silent && ((onset && (this.echo < this.base * this.o.onRatio || v <= this.known)) || v <= this.echo * jump)) this.echo = Math.max(this.echo, v);
      }
      if (!this.silent && this.age < ECHO_GRACE) return null;
    }
    const echo = this.strict && !tailing && !this.silent && this.onset ? Math.max(this.echo, this.known) : this.echo;
    const hi = Math.max(this.o.minRms * k, this.floor * this.o.onRatio * k, echo * this.o.echoRatio);
    const lo = Math.max(this.o.minRms * 0.6, this.floor * this.o.offRatio);
    if (!this.on) {
      if (this.warm < WARM_FRAMES) {
        this.floor = this.warm++ ? this.floor + (rms - this.floor) * 0.3 : rms;
        return null;
      }
      if (rms < hi && !(tailing && this.tail > 0) && (!this.strict || rms < this.floor)) this.floor += (rms - this.floor) * (rms < this.floor ? 0.2 : 0.01);
      if (rms >= hi) {
        this.run++;
        if (this.run >= (this.strict && !tailing ? this.o.strictFrames : this.o.startFrames)) {
          this.on = true;
          this.before = this.strict ? [this.silent, this.known] : null;
          if (this.strict) this.silent = false;
          this.run = 0;
          this.pre = false;
          this.quiet = 0;
          return 'start';
        }
        if (!this.strict && !this.pre && this.run >= this.o.preFrames) {
          this.pre = true;
          return 'pre';
        }
      } else {
        this.run = this.strict && !tailing && (this.silent || this.known || !this.onset) ? Math.max(0, this.run - (rms >= lo ? 0 : DIP)) : 0;
        if (this.pre) {
          this.pre = false;
          return 'drop';
        }
      }
      return null;
    }
    if (rms >= lo) {
      this.quiet = 0;
      this.floor += (rms - this.floor) * 0.0002;
      return null;
    }
    this.quiet += FRAME_MS;
    if (this.quiet >= this.o.hangMs) {
      this.on = false;
      this.lastGap = this.quiet;
      this.quiet = 0;
      return 'end';
    }
    return null;
  }
}
