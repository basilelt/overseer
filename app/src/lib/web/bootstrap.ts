import { Buffered, indexOf, text, utf8 } from './bytes';
import { BANNER } from './mux';

export const SCRIPT = [
  'r="$HOME/.overseer/server"',
  'b=$(ls -t "$r"/*/overseer 2>/dev/null | head -n 1)',
  '[ -n "$b" ] || b=$(command -v overseer)',
  'i=-; [ -n "$b" ] && i=$("$b" version 2>/dev/null | cut -d" " -f2)',
  'echo "SB:HELLO $(uname -s) $(uname -m) ${i:--}"',
  'read c s h || exit 1',
  '[ -n "$b" ] || exit 1',
  '"$b" daemon --detach >&2 || { echo "SB:ERROR the daemon did not start, see its daemon.log"; exit 4; }',
  'exec "$b" proxy',
].join('; ');

export const COMMAND = `exec sh -c '${SCRIPT}'`;

export const NOT_INSTALLED = 'the overseer server is not installed on this host';

export type Hello = { kind: 'ready'; platform: string; version: string | null } | { kind: 'error'; message: string };

export function parseHello(line: string): Hello | null {
  const l = line.trim();
  if (l.startsWith('SB:ERROR ')) return { kind: 'error', message: l.slice(9) };
  const rest = l.startsWith('SB:HELLO ') ? l.slice(9).split(/\s+/) : null;
  if (!rest || rest.length < 3) return null;
  const [os, arch, v] = rest;
  return { kind: 'ready', platform: `${os.toLowerCase()}-${arch}`, version: v === '-' ? null : v };
}

export class LineWaiter {
  private buf = new Buffered();

  constructor(private readonly done: (line: string) => boolean) {}

  push(d: Uint8Array): { line: string; rest: Uint8Array } | null {
    this.buf.push(d);
    for (;;) {
      const all = this.buf.peek();
      const at = indexOf(all, utf8('\n'));
      if (at < 0) return null;
      const line = text(this.buf.take(at + 1).subarray(0, at)).replace(/\r$/, '');
      if (this.done(line)) return { line, rest: this.buf.takeAll() };
    }
  }
}

export const isHello = (l: string): boolean => l.startsWith('SB:HELLO ') || l.startsWith('SB:ERROR ');
export const isBanner = (l: string): boolean => l === BANNER.trim() || l.startsWith('SB:ERROR ');
