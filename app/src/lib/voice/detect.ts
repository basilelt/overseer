import { voiceFetch } from './net';
export const STT_PORTS = [8000, 8080, 8178, 9000];
export const STT_PATH = '/v1/audio/transcriptions';

async function listens(port: number, fetcher: typeof fetch, ms: number): Promise<boolean> {
  const ctl = new AbortController();
  const timer = setTimeout(() => ctl.abort(), ms);
  try {
    await fetcher(`http://127.0.0.1:${port}/v1/models`, { mode: 'no-cors', signal: ctl.signal });
    return true;
  } catch {
    return false;
  } finally {
    clearTimeout(timer);
  }
}

export async function detectStt(fetcher: typeof fetch = voiceFetch, ms = 800): Promise<string | null> {
  const hits = await Promise.all(STT_PORTS.map((p) => listens(p, fetcher, ms)));
  const i = hits.indexOf(true);
  return i < 0 ? null : `http://127.0.0.1:${STT_PORTS[i]}${STT_PATH}`;
}
