import type { RawTransport } from './ssh/types';

export function relayUrl(base: string, host: string, port: number): string {
  const u = new URL(base);
  if (u.protocol !== 'wss:' && u.protocol !== 'ws:') throw new Error('the relay address must start with wss:// or ws://');
  u.searchParams.set('to', `${host.includes(':') ? `[${host}]` : host}:${port}`);
  return u.toString();
}

export function relayError(base: string): string {
  return `could not reach the relay at ${base}: check that it runs, that its address is right and that it allows this page and this host:port`;
}

export function connectRelay(url: string, WS: typeof WebSocket = WebSocket): Promise<RawTransport> {
  return new Promise((resolve, reject) => {
    let ws: WebSocket;
    try {
      ws = new WS(url);
    } catch (e) {
      return reject(e instanceof Error ? e : new Error(String(e)));
    }
    ws.binaryType = 'arraybuffer';
    let up = false;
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
      if (!up) reject(new Error(relayError(url.split('?')[0])));
    };
    ws.onclose = (e) => {
      if (!up) reject(new Error(relayError(url.split('?')[0])));
      else t.onClose?.(e.reason || undefined);
    };
  });
}
