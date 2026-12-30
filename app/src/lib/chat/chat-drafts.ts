import { Drafts } from '../drafts';
import { KEY_DRAFTS_CHAT } from '../storage';

export const chatDrafts = new Drafts(KEY_DRAFTS_CHAT);

const open = new Map<string, Set<(text: string) => void>>();

const joined = (draft: string, text: string) => (draft.trim() ? `${draft.trimEnd()}\n${text}` : text);

/** Puts text into the message box of a session, after what is already there, whether or not it is on screen. */
export function appendDraft(lineId: string, text: string) {
  const next = joined(chatDrafts.get(lineId) ?? '', text);
  chatDrafts.set(lineId, next);
  open.get(lineId)?.forEach((fn) => fn(next));
}

export function onDraftAppended(lineId: string, fn: (text: string) => void): () => void {
  const set = open.get(lineId) ?? new Set();
  open.set(lineId, set.add(fn));
  return () => {
    set.delete(fn);
    if (!set.size) open.delete(lineId);
  };
}
