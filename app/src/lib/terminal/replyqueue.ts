export const SLOT_TIMEOUT_MS = 3000;

type Entry = { data?: string; open: boolean; timer?: ReturnType<typeof setTimeout> };

export class ReplyQueue {
  private line: Entry[] = [];

  constructor(
    private write: (data: string) => unknown,
    private timeout = SLOT_TIMEOUT_MS,
  ) {}

  send(data: string): void {
    if (!this.line.length) return this.emit(data);
    this.line.push({ data, open: false });
  }

  slot(): (data?: string) => void {
    const entry: Entry = { open: true };
    this.line.push(entry);
    const settle = (data?: string) => {
      if (!entry.open) return;
      clearTimeout(entry.timer);
      entry.open = false;
      entry.data = data;
      this.drain();
    };
    entry.timer = setTimeout(() => settle(), this.timeout);
    return settle;
  }

  private drain(): void {
    while (this.line.length && !this.line[0].open) {
      const { data } = this.line.shift()!;
      if (data) this.emit(data);
    }
  }

  private emit(data: string): void {
    try {
      this.write(data);
    } catch (e) {
      console.warn('terminal reply failed', e);
    }
  }
}
