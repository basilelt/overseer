import { sendRequest, sendResult } from '../chat/composer';
import type { BroadcastRequest, BroadcastResponse, ChatEntry, ChatPage } from '../types';
import { NoSession, type Reply, type Ticket } from './core';

export interface AgentPort {
  selectedLine(): string | null;
  state(lineId: string): { busy: boolean; needsInput: boolean } | null;
  broadcast(req: BroadcastRequest): Promise<BroadcastResponse>;
  chat(lineId: string, q: { after?: number; limit?: number }): Promise<ChatPage>;
  onActivity(fn: () => void): () => void;
}

const noTranscript = (e: unknown) => (e as { status?: number } | null)?.status === 409;

export const QUIET_MS = 1500;
export const REPLY_MAX_MS = 6 * 60 * 60_000;
export const NO_TRANSCRIPT_MS = 30_000;
export const RETRY_MS = 5000;

export async function sendTo(port: AgentPort, text: string, lineId: string): Promise<Ticket> {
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

interface Turn {
  reply: Reply | null;
  over: boolean;
}

/** The last thing the agent said to this message, and whether another message followed it. */
function turnOf(entries: ChatEntry[], t: Ticket, whole: boolean): Turn | null {
  const head = t.text?.slice(0, 30) ?? '';
  const says = (e: ChatEntry) => e.kind === 'user' && (e.text ?? '').includes(head);
  const named = !head ? -1 : whole ? entries.map(says).lastIndexOf(true) : entries.findIndex(says);
  if (t.queued && head && named < 0) return null;
  if (whole && head && named < 0) return null;
  const mine = named >= 0 ? named : entries.findIndex((e) => e.kind === 'user');
  const next = entries.findIndex((e, i) => i > mine && mine >= 0 && e.kind === 'user');
  const list = entries.slice(mine + 1, next < 0 ? undefined : next);
  const last = list.filter((e) => e.kind === 'assistant' && e.text?.trim()).pop();
  return { reply: last ? { id: last.id, text: last.text! } : null, over: next >= 0 };
}

/** Resolves with the reply once the agent is done; what it says before asking for something goes to `interim`. */
export function awaitReply(port: AgentPort, t: Ticket, signal: AbortSignal, interim: (r: Reply) => void = () => {}, quietMs = QUIET_MS, maxMs = REPLY_MAX_MS): Promise<Reply | null> {
  return new Promise((resolve) => {
    const seen = new Map<string, ChatEntry>();
    let cursor = t.cursor;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let off = () => {};
    let over = false;
    let worked = false;
    let whole = false;
    let fails = 0;
    let asked = '';
    const since = Date.now();
    const finish = (r: Reply | null) => {
      if (over) return;
      over = true;
      clearTimeout(timer);
      clearTimeout(cap);
      off();
      signal.removeEventListener('abort', onAbort);
      resolve(r);
    };
    const onAbort = () => finish(null);
    const cap = setTimeout(() => finish(null), maxMs);
    const check = async () => {
      const st = port.state(t.lineId);
      if (!st) return finish(null);
      if (st.busy && !st.needsInput) {
        worked = true;
        return;
      }
      try {
        const page = await port.chat(t.lineId, { after: cursor });
        fails = 0;
        if (page.reset) {
          seen.clear();
          whole = true;
        }
        cursor = page.reset ? page.cursor : Math.max(cursor, page.cursor);
        for (const e of page.entries) seen.set(e.id, e);
      } catch (e) {
        if (!noTranscript(e)) return bump(Math.min(60_000, RETRY_MS * 2 ** fails++));
        if (worked || Date.now() - since >= NO_TRANSCRIPT_MS) return finish(null);
        return bump(NO_TRANSCRIPT_MS);
      }
      if (over) return;
      const turn = turnOf([...seen.values()].sort((a, b) => a.seq - b.seq), t, whole);
      if (!turn) return;
      if (turn.over) return finish(turn.reply);
      if (!turn.reply) return;
      if (!st.needsInput) return finish(turn.reply);
      if (turn.reply.id !== asked) interim(turn.reply);
      asked = turn.reply.id;
    };
    let due = Infinity;
    const bump = (ms = quietMs) => {
      if (over || due <= Date.now() + ms) return;
      clearTimeout(timer);
      due = Date.now() + ms;
      timer = setTimeout(() => {
        due = Infinity;
        void check();
      }, ms);
    };
    if (signal.aborted) return finish(null);
    signal.addEventListener('abort', onAbort);
    off = port.onActivity(() => bump());
    bump();
  });
}
