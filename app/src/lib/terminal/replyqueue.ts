export const SLOT_TIMEOUT_MS = 3000;

type Entry = { data?: string; open: boolean; until: number };

export class ReplyQueue {
  private line: Entry[] = [];
  private timer: ReturnType<typeof setTimeout> | null = null;

  constructor(
    private write: (data: string) => unknown,
    private timeout = SLOT_TIMEOUT_MS,
  ) {}

  send(data: string): void {
    if (!this.line.length) return this.emit(data);
    this.line.push({ data, open: false, until: 0 });
  }

  slot(): (data?: string) => void {
    const entry: Entry = { open: true, until: performance.now() + this.timeout };
    this.line.push(entry);
    this.arm();
    return (data) => {
      if (!entry.open) return;
      entry.open = false;
      entry.data = data;
      if (this.line[0] === entry) this.disarm();
      this.drain();
    };
  }

  dispose(): void {
    this.disarm();
    this.line = [];
  }

  private arm(wait = this.timeout): void {
    if (this.timer || !this.line[0]?.open) return;
    const head = this.line[0];
    this.timer = setTimeout(() => {
      this.timer = null;
      head.open = false;
      const now = performance.now();
      for (const e of this.line) if (e.until <= now) e.open = false;
      this.drain(true);
    }, wait);
  }

  private disarm(): void {
    if (this.timer) clearTimeout(this.timer);
    this.timer = null;
  }

  private drain(stuck = false): void {
    while (this.line.length && !this.line[0].open) {
      const { data } = this.line.shift()!;
      if (data) this.emit(data);
    }
    this.arm(stuck && this.line[0]?.open ? this.line[0].until - performance.now() : undefined);
  }

  private emit(data: string): void {
    try {
      this.write(data);
    } catch (e) {
      console.warn('terminal reply failed', e);
    }
  }
}
