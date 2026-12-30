import { WebError } from './errors';
import type { RawTransport } from './ssh/types';

export function relayUrl(base: string, host: string, port: number): string {
  const u = new URL(base);
  if (u.protocol !== 'wss:' && u.protocol !== 'ws:') throw new WebError('relayScheme');
  u.searchParams.set('to', `${host.includes(':') ? `[${host}]` : host}:${port}`);
  return u.toString();
}

export function relayError(base: string): WebError {
  return new WebError('relayUnreachable', { url: base });
}

export function connectRelay(url: string, signal?: AbortSignal, WS: typeof WebSocket = WebSocket): Promise<RawTransport> {
  return new Promise((resolve, reject) => {
    let ws: WebSocket;
    try {
      ws = new WS(url);
    } catch (e) {
      return reject(e instanceof Error ? e : new Error(String(e)));
    }
    ws.binaryType = 'arraybuffer';
    let up = false;
    // Chromium queues every later socket to this address behind one that is still connecting.
    signal?.addEventListener('abort', () => {
      if (up) return;
      ws.close();
      reject(new WebError('cancelled'));
    });
    const t: RawTransport = {
      onData: null,
      onClose: null,
      write: (d) => {
        if (ws.readyState === WS.OPEN) ws.send(d as BufferSource);
      },
      close: () => ws.close(),
    };
    ws.onopen = () => {
      up = true;
      resolve(t);
    };
    ws.onmessage = (e) => {
      if (e.data instanceof ArrayBuffer) t.onData?.(new Uint8Array(e.data));
    };
    ws.onerror = () => {
      if (!up) reject(relayError(url.split('?')[0]));
    };
    ws.onclose = (e) => {
      if (!up) reject(relayError(url.split('?')[0]));
      else t.onClose?.(e.reason || undefined);
    };
  });
}
