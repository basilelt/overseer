export const FRAME_MS = 20;
export const WARM_FRAMES = 25;

export interface VadOptions {
  minRms: number;
  onRatio: number;
  offRatio: number;
  startFrames: number;
  hangMs: number;
  strictRatio: number;
  strictFrames: number;
}

export const VAD_DEFAULTS: VadOptions = {
  minRms: 0.012,
  onRatio: 3,
  offRatio: 1.8,
  startFrames: 6,
  hangMs: 900,
  strictRatio: 1.6,
  strictFrames: 14,
};

export type VadEvent = 'start' | 'end' | null;

export class Vad {
  private o: VadOptions;
  private floor = 0.004;
  private run = 0;
  private quiet = 0;
  private on = false;
  private strict = false;
  private warm = 0;

  constructor(opts: Partial<VadOptions> = {}) {
    this.o = { ...VAD_DEFAULTS, ...opts };
  }

  get speaking(): boolean {
    return this.on;
  }

  get noiseFloor(): number {
    return this.floor;
  }

  setStrict(strict: boolean) {
    this.strict = strict;
    if (strict && !this.on) this.run = 0;
  }

  setHang(ms: number) {
    this.o.hangMs = ms;
  }

  reset(recalibrate = false) {
    this.run = 0;
    this.quiet = 0;
    this.on = false;
    if (recalibrate) this.warm = 0;
  }

  push(rms: number): VadEvent {
    const k = this.strict ? this.o.strictRatio : 1;
    const hi = Math.max(this.o.minRms * k, this.floor * this.o.onRatio * k);
    const lo = Math.max(this.o.minRms * 0.6, this.floor * this.o.offRatio);
    if (!this.on) {
      if (this.warm < WARM_FRAMES) {
        this.floor = this.warm++ ? this.floor + (rms - this.floor) * 0.3 : rms;
        return null;
      }
      this.floor += (rms - this.floor) * (rms < this.floor ? 0.2 : 0.01);
      if (rms >= hi) {
        this.run++;
        if (this.run >= (this.strict ? this.o.strictFrames : this.o.startFrames)) {
          this.on = true;
          this.run = 0;
          this.quiet = 0;
          return 'start';
        }
      } else this.run = 0;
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
      this.quiet = 0;
      return 'end';
    }
    return null;
  }
}
