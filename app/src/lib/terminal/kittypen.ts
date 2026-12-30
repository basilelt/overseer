const ESC = 0x1b;
const OPEN = 0x5b;
const SGR = 0x6d;
const RIS = 0x63;
const DECSC = 0x37;
const DECRC = 0x38;
const MAX_CSI = 64;
const decoder = new TextDecoder();

export class Pen {
  private fg: string | null = null;
  private bg: string | null = null;
  private tail: Uint8Array | null = null;
  private saved: [string | null, string | null] = [null, null];

  reset(): void {
    this.fg = this.bg = this.tail = null;
    this.saved = [null, null];
  }

  restore(): string {
    return `\x1b[39;49${this.fg ? `;${this.fg}` : ''}${this.bg ? `;${this.bg}` : ''}m`;
  }

  feed(bytes: Uint8Array): void {
    let data = bytes;
    if (this.tail) {
      data = new Uint8Array(this.tail.length + bytes.length);
      data.set(this.tail);
      data.set(bytes, this.tail.length);
      this.tail = null;
    }
    const n = data.length;
    let i = data.indexOf(ESC);
    while (i >= 0) {
      if (i + 1 >= n) return void (this.tail = data.slice(i));
      if (data[i + 1] === RIS) {
        this.fg = this.bg = null;
        this.saved = [null, null];
      } else if (data[i + 1] === DECSC) this.saved = [this.fg, this.bg];
      else if (data[i + 1] === DECRC) [this.fg, this.bg] = this.saved;
      if (data[i + 1] !== OPEN) {
        i = data.indexOf(ESC, i + 1);
        continue;
      }
      let j = i + 2;
      while (j < n && data[j] >= 0x30 && data[j] <= 0x3f) j++;
      const paramsEnd = j;
      while (j < n && data[j] >= 0x20 && data[j] <= 0x2f) j++;
      if (j >= n) {
        if (n - i <= MAX_CSI) this.tail = data.slice(i);
        return;
      }
      if (data[j] === SGR && j === paramsEnd && (paramsEnd === i + 2 || data[i + 2] <= 0x3b)) this.apply(decoder.decode(data.subarray(i + 2, paramsEnd)));
      i = data.indexOf(ESC, j);
    }
  }

  private apply(params: string): void {
    const tokens = params === '' ? ['0'] : params.split(';');
    for (let k = 0; k < tokens.length; k++) {
      const t = tokens[k];
      if (t.includes(':')) {
        const sub = t.split(':');
        if (sub[0] === '38' || sub[0] === '48') {
          const colour = sub[1] === '5' && sub[2] ? `${sub[0]};5;${sub[2]}` : sub[1] === '2' && sub.length >= 5 ? `${sub[0]};2;${sub.slice(-3).join(';')}` : null;
          if (colour) this.set(sub[0], colour);
        }
        continue;
      }
      const code = t === '' ? 0 : Number(t);
      if (code === 0) this.fg = this.bg = null;
      else if (code === 39) this.fg = null;
      else if (code === 49) this.bg = null;
      else if ((code >= 30 && code <= 37) || (code >= 90 && code <= 97)) this.fg = t;
      else if ((code >= 40 && code <= 47) || (code >= 100 && code <= 107)) this.bg = t;
      else if (code === 38 || code === 48 || code === 58) {
        const mode = tokens[k + 1];
        const len = mode === '5' ? 2 : mode === '2' ? 4 : 0;
        if (len && k + len < tokens.length && code !== 58) this.set(t, tokens.slice(k, k + 1 + len).join(';'));
        k += len;
      }
    }
  }

  private set(code: string, colour: string): void {
    if (code === '38') this.fg = colour;
    else this.bg = colour;
  }
}
