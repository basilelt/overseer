import { invoke } from '@tauri-apps/api/core';
import * as CMD from '../daemon/tauri-commands';
import { isTauri } from '../platform';

interface Reply {
  status: number;
  body: string;
}

function base64(bytes: Uint8Array): string {
  let s = '';
  for (let i = 0; i < bytes.length; i += 0x8000) s += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(s);
}

export async function tauriFetch(url: string, init: RequestInit = {}): Promise<Response> {
  if (init.signal?.aborted) throw new DOMException('aborted', 'AbortError');
  if (!init.body) {
    if (!(await invoke<boolean>(CMD.voiceProbe, { url }))) throw new TypeError('connection refused');
    return new Response('');
  }
  const req = new Request('http://voice.invalid/', { method: 'POST', body: init.body });
  const bytes = new Uint8Array(await req.arrayBuffer());
  if (init.signal?.aborted) throw new DOMException('aborted', 'AbortError');
  const headers = new Headers(init.headers);
  const key = headers.get('authorization')?.replace(/^Bearer\s+/i, '') ?? null;
  const call = invoke<Reply>(CMD.voicePost, { url, contentType: req.headers.get('content-type') ?? 'application/octet-stream', key, body: base64(bytes) });
  let off = () => {};
  const aborted = new Promise<never>((_, reject) => {
    const h = () => reject(new DOMException('aborted', 'AbortError'));
    init.signal?.addEventListener('abort', h);
    off = () => init.signal?.removeEventListener('abort', h);
  });
  aborted.catch(() => {});
  try {
    const r = await Promise.race([call, aborted]);
    return new Response(r.body, { status: r.status });
  } catch (e) {
    if ((e as { name?: string }).name === 'AbortError') throw e;
    throw new TypeError(String(e));
  } finally {
    off();
  }
}

export const voiceFetch: typeof fetch = (input, init) => (isTauri() ? tauriFetch(String(input), init) : fetch(input, init));
