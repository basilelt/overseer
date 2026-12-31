import { sendRequest, sendResult } from '../chat/composer';
import { fullText } from '../chat/pastes';
import type { BroadcastRequest, BroadcastResponse, ChatEntry, ChatPage } from '../types';
import { NoSession, type Reply, type Ticket } from './core';

export interface AgentPort {
  selectedLine(): string | null;
  state(lineId: string): { busy: boolean; needsInput: boolean } | null;
  broadcast(req: BroadcastRequest): Promise<BroadcastResponse>;
  chat(lineId: string, q: { after?: number; before?: number; limit?: number }): Promise<ChatPage>;
  onActivity(fn: () => void): () => void;
}

const noTranscript = (e: unknown) => (e as { status?: number } | null)?.status === 409;

export const QUIET_MS = 1500;
export const REPLY_MAX_MS = 6 * 60 * 60_000;
export const NO_TRANSCRIPT_MS = 30_000;
export const RETRY_MS = 5000;
export const MAX_RETRIES = 6;
export const MAX_PAGES = 20;

const time = (e: ChatEntry | undefined) => (e?.at && Date.parse(e.at)) || 0;

export async function sendTo(port: AgentPort, text: string, lineId: string, signal?: AbortSignal): Promise<Ticket> {
  const st = port.state(lineId);
  if (!st) throw new NoSession('session is gone');
  const { cursor, last, lastId } = await port.chat(lineId, { limit: 1 }).then(
    (p) => ({ cursor: p.cursor, last: time(p.entries.at(-1)), lastId: p.entries.at(-1)?.id }),
    (e) => {
      if (noTranscript(e)) return { cursor: 0, last: 0, lastId: undefined };
      throw e;
    },
  );
  // The session may have started to work since the app last heard of it: always let it queue.
  const req = sendRequest(text, lineId, 'queue');
  if (!req) throw new Error('nothing to send');
  signal?.throwIfAborted();
  const out = sendResult((await port.broadcast(req)).results);
  if (out.kind === 'busy' || out.kind === 'failed') throw new Error(out.reason);
  return { lineId, cursor, last, lastId, text: req.text, queued: st.busy || out.kind === 'queued' };
}

interface Turn {
  reply: Reply | null;
  over: boolean;
}

const plain = (s: string | null | undefined) => (s ?? '').replace(/\s+/g, ' ').trim();

const HEAD = 30;

/** Messages of a session that an answer is already awaited for: the same words can be sent twice. */
const claims = new Map<string, { waiting: number; taken: Map<symbol, string> }>();

/** The entry of this message, that no other message being waited for has taken. */
function find(entries: ChatEntry[], t: Ticket, whole: boolean, me: symbol): number {
  const text = plain(t.text);
  if (!text) return -1;
  const claimed = claims.get(t.lineId)!.taken;
  const taken = new Set([...claimed].filter(([who]) => who !== me).map(([, id]) => id));
  const pick = (is: (said: string) => boolean) => {
    const hits = entries.map((e) => e.kind === 'user' && e.id !== t.lastId && !taken.has(e.id) && is(plain(fullText(e))));
    // Times are whole seconds: one dated like the last entry before the message is only taken without a later one.
    const first = hits.findIndex((hit, i) => hit && (!whole || (!!t.last && time(entries[i]) !== t.last)));
    return first >= 0 ? first : hits.lastIndexOf(true);
  };
  const exact = pick((said) => said === text);
  // The transcript shortens a long message or wraps it; the start of a short one can be in any other.
  const at = exact >= 0 || text.length < HEAD ? exact : pick((said) => said.includes(text.slice(0, HEAD)));
  if (at >= 0) claimed.set(me, entries[at].id);
  return at;
}

/** The last thing the agent said to this message, and whether another message followed it. */
function turnOf(entries: ChatEntry[], t: Ticket, whole: boolean, me: symbol): Turn | null {
  const latest = whole && !t.last;
  const named = find(entries, t, whole, me);
  if (t.text && named < 0 && t.queued) return null;
  const users = entries.map((e) => e.kind === 'user');
  const mine = named >= 0 ? named : latest ? users.lastIndexOf(true) : users.indexOf(true);
  const next = entries.findIndex((e, i) => i > mine && mine >= 0 && e.kind === 'user');
  const list = entries.slice(mine + 1, next < 0 ? undefined : next);
  const last = list.filter((e) => e.kind === 'assistant' && e.text?.trim()).pop();
  return { reply: last ? { id: last.id, text: last.text! } : null, over: next >= 0 };
}

/** Resolves with the reply once the agent is done; what it says before asking for something goes to `interim`. */
export function awaitReply(port: AgentPort, t: Ticket, signal: AbortSignal, interim: (r: Reply) => void = () => {}, quietMs = QUIET_MS, maxMs = REPLY_MAX_MS): Promise<Reply | null> {
  return new Promise((resolve) => {
    const seen = new Map<string, ChatEntry>();
    const me = Symbol();
    const line = claims.get(t.lineId) ?? { waiting: 0, taken: new Map<symbol, string>() };
    line.waiting++;
    claims.set(t.lineId, line);
    let cursor = t.cursor;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let off = () => {};
    let over = false;
    let worked = false;
    let whole = false;
    let more = false;
    let paging = 0;
    let fails = 0;
    let asked = '';
    const since = Date.now();
    const finish = (r: Reply | null) => {
      if (over) return;
      over = true;
      if (!--line.waiting) claims.delete(t.lineId);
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
        if (page.reset) {
          seen.clear();
          whole = true;
          more = page.more;
          paging = MAX_PAGES;
        }
        cursor = page.reset ? page.cursor : Math.max(cursor, page.cursor);
        for (const e of page.entries) seen.set(e.id, e);
        for (; paging > 0 && !over; paging--) {
          const list = [...seen.values()];
          const reached = t.last ? list.some((e) => e.at && time(e) < t.last!) : list.some((e) => e.kind === 'user' && plain(fullText(e)) === plain(t.text));
          if (!more || !list.length || reached) paging = 0;
          else {
            const older = await port.chat(t.lineId, { before: Math.min(...list.map((e) => e.seq)) });
            more = older.more && older.entries.length > 0;
            for (const e of older.entries) seen.set(e.id, e);
          }
        }
        fails = 0;
        if (whole && t.last) for (const e of [...seen.values()]) if (e.at && time(e) < t.last) seen.delete(e.id);
      } catch (e) {
        if (!noTranscript(e)) return fails < MAX_RETRIES ? bump(RETRY_MS * 2 ** fails++) : undefined;
        if (worked || Date.now() - since >= NO_TRANSCRIPT_MS) return finish(null);
        return bump(NO_TRANSCRIPT_MS);
      }
      if (over) return;
      const turn = turnOf([...seen.values()].sort((a, b) => a.seq - b.seq), t, whole, me);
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
