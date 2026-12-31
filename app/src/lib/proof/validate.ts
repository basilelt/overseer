import { DaemonError } from '../daemon/client';

export const MAX_FILE = 8 * 1024 * 1024;
export const MAX_COUNT = 20;

const MIMES: Record<string, [string, 'image' | 'video']> = {
  png: ['image/png', 'image'],
  jpg: ['image/jpeg', 'image'],
  jpeg: ['image/jpeg', 'image'],
  gif: ['image/gif', 'image'],
  webp: ['image/webp', 'image'],
  webm: ['video/webm', 'video'],
  mp4: ['video/mp4', 'video'],
};

const bad = (m: string) => new DaemonError(400, m);

export const mimeOf = (ext: string) => MIMES[ext];

export function cleanText(v: unknown, max: number): string | undefined {
  if (typeof v !== 'string') return undefined;
  const s = [...v.trim()].slice(0, max).join('');
  return s || undefined;
}

export function loopbackTarget(url: string): { host: string; port: number } {
  const at = url.indexOf('://');
  if (at < 0) throw bad('url must start with http:// or https://');
  const scheme = url.slice(0, at);
  const rest = url.slice(at + 3);
  if (scheme !== 'http' && scheme !== 'https') throw bad('url must start with http:// or https://');
  const auth = rest.split(/[/?#]/)[0];
  if (auth.includes('@')) throw bad('url may not carry credentials');
  let host: string;
  let port: string | undefined;
  if (auth.startsWith('[')) {
    const close = auth.indexOf(']');
    if (close < 0) throw bad('invalid url');
    host = auth.slice(1, close);
    const tail = auth.slice(close + 1);
    port = tail.startsWith(':') ? tail.slice(1) : undefined;
  } else {
    const c = auth.lastIndexOf(':');
    host = c < 0 ? auth : auth.slice(0, c);
    port = c < 0 ? undefined : auth.slice(c + 1);
  }
  let n = scheme === 'http' ? 80 : 443;
  if (port !== undefined) {
    if (!/^\d+$/.test(port) || Number(port) > 65535) throw bad('invalid port in url');
    n = Number(port);
  }
  if (!/^[A-Za-z0-9.:-]*$/.test(host)) throw bad('invalid host in url');
  const octets = host.split('.');
  const v4 = octets.length === 4 && octets.every((o) => /^(0|[1-9]\d{0,2})$/.test(o) && Number(o) <= 255);
  const local = host === 'localhost' || host.endsWith('.localhost') || host === '::1' || (v4 && octets[0] === '127');
  if (!local) throw bad('a proof captures the app you are developing: use a localhost url');
  return { host, port: n };
}

function dim(body: Record<string, unknown>, key: string, lo: number, hi: number, def: number): number {
  const v = body[key];
  if (v === undefined || v === null) return def;
  if (typeof v !== 'number' || !Number.isInteger(v) || v < lo || v > hi) throw bad(`${key} must be between ${lo} and ${hi}`);
  return v;
}

export interface CaptureArgs {
  url: string;
  host: string;
  port: number;
  name: string;
  note?: string;
  dark: boolean;
}

export function checkCapture(body: unknown): CaptureArgs {
  const b = (body && typeof body === 'object' ? body : {}) as Record<string, unknown>;
  const url = typeof b.url === 'string' ? b.url.trim() : '';
  if (!url) throw bad('url required');
  const { host, port } = loopbackTarget(url);
  dim(b, 'width', 200, 3840, 1280);
  dim(b, 'height', 200, 4000, 800);
  dim(b, 'waitMs', 0, 10_000, 1000);
  const theme = typeof b.theme === 'string' ? b.theme : 'light';
  if (theme !== 'light' && theme !== 'dark') throw bad('theme must be light or dark');
  return { url, host, port, name: cleanText(b.name, 80) ?? url, note: cleanText(b.note, 500), dark: theme === 'dark' };
}

export interface AttachArgs {
  path: string;
  name: string;
  note?: string;
  ext: string;
}

export function checkAttach(body: unknown, files: Record<string, number>, worktree = '/tmp'): AttachArgs & { size: number } {
  const b = (body && typeof body === 'object' ? body : {}) as Record<string, unknown>;
  const raw = typeof b.path === 'string' && b.path ? b.path : '';
  if (!raw) throw bad('path required');
  if (!/^\/|^[A-Za-z]:[\\/]/.test(raw)) throw bad('path must be absolute');
  const base = raw.split(/[\\/]/).pop() ?? '';
  const dot = base.lastIndexOf('.');
  const ext = dot > 0 ? base.slice(dot + 1).toLowerCase() : '';
  if (!mimeOf(ext)) throw bad('a proof is a png, jpg, gif, webp, webm or mp4 file');
  const size = files[raw];
  if (size === undefined) throw bad(`${raw}: no such file`);
  if (!raw.startsWith('/tmp/') && !raw.startsWith(`${worktree}/`)) {
    throw new DaemonError(403, `${raw} is outside the task's worktree and the temporary directory: copy the file into ${worktree} and attach the copy`);
  }
  if (size === 0) throw bad('the file is empty');
  if (size > MAX_FILE) throw new DaemonError(413, 'a proof file may not exceed 8 MB');
  return { path: raw, ext, size, name: cleanText(b.name, 80) ?? base.slice(0, dot > 0 ? dot : undefined), note: cleanText(b.note, 500) };
}
