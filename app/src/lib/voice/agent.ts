import { sendRequest, sendResult } from '../chat/composer';
import type { BroadcastRequest, BroadcastResponse, ChatEntry, ChatPage } from '../types';
import { NoSession, type Ticket } from './core';
import { lastReply } from './speech-text';

export interface AgentPort {
  selectedLine(): string | null;
  state(lineId: string): { busy: boolean; needsInput: boolean } | null;
  broadcast(req: BroadcastRequest): Promise<BroadcastResponse>;
  chat(lineId: string, q: { after?: number; limit?: number }): Promise<ChatPage>;
  onActivity(fn: () => void): () => void;
}

const noTranscript = (e: unknown) => (e as { status?: number } | null)?.status === 409;

export const QUIET_MS = 1500;
export const REPLY_MAX_MS = 15 * 60_000;

export async function sendTo(port: AgentPort, text: string): Promise<Ticket> {
  const lineId = port.selectedLine();
  if (!lineId) throw new NoSession('no session selected');
  const st = port.state(lineId);
  if (!st) throw new NoSession('session is gone');
  const cursor = await port.chat(lineId, { limit: 1 }).then(
    (p) => p.cursor,
    (e) => {
      if (noTranscript(e)) return 0;
      throw e;
    },
  );
  const req = sendRequest(text, lineId, st.busy ? 'queue' : 'idle');
  if (!req) throw new Error('nothing to send');
  const out = sendResult((await port.broadcast(req)).results);
  if (out.kind === 'busy' || out.kind === 'failed') throw new Error(out.reason);
  return { lineId, cursor, text: req.text, queued: st.busy || out.kind === 'queued' };
}

export function awaitReply(port: AgentPort, t: Ticket, signal: AbortSignal, quietMs = QUIET_MS, maxMs = REPLY_MAX_MS): Promise<string> {
  return new Promise((resolve) => {
    const seen = new Map<string, ChatEntry>();
    let cursor = t.cursor;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let off = () => {};
    let over = false;
    const finish = (text: string) => {
      if (over) return;
      over = true;
      clearTimeout(timer);
      clearTimeout(cap);
      off();
      signal.removeEventListener('abort', onAbort);
      resolve(text);
    };
    const onAbort = () => finish('');
    const cap = setTimeout(() => finish(''), maxMs);
    const check = async () => {
      const st = port.state(t.lineId);
      if (!st) return finish('');
      if (st.busy && !st.needsInput) return;
      try {
        const page = await port.chat(t.lineId, { after: cursor });
        cursor = Math.max(cursor, page.cursor);
        for (const e of page.entries) seen.set(e.id, e);
      } catch (e) {
        if (noTranscript(e)) finish('');
        return;
      }
      const list = [...seen.values()].sort((a, b) => a.seq - b.seq);
      const head = t.text?.slice(0, 30) ?? '';
      const mine = list.findIndex((e) => e.kind === 'user' && (e.text ?? '').includes(head));
      if (t.queued && head && mine < 0) return;
      const r = lastReply(t.queued && head ? list.slice(mine) : list);
      if (r && !over) finish(r.text);
    };
    const bump = () => {
      if (timer) return;
      timer = setTimeout(() => {
        timer = undefined;
        void check();
      }, quietMs);
    };
    if (signal.aborted) return finish('');
    signal.addEventListener('abort', onAbort);
    off = port.onActivity(bump);
    bump();
  });
}
