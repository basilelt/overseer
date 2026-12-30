export class ReplyQueue {
  private line: { data?: string; open: boolean }[] = [];

  constructor(private write: (data: string) => unknown) {}

  send(data: string): void {
    if (!this.line.length) return this.emit(data);
    this.line.push({ data, open: false });
  }

  slot(): (data?: string) => void {
    const entry: { data?: string; open: boolean } = { open: true };
    this.line.push(entry);
    return (data) => {
      if (!entry.open) return;
      entry.open = false;
      entry.data = data;
      this.drain();
    };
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
