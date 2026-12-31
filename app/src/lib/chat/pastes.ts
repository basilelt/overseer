import type { ChatEntry } from '../types';

export type Pastes = NonNullable<ChatEntry['pastes']>;
export type Part = { text: string } | { paste: Pastes[number]; lines: number };

const MARK = /\[Pasted text #(\d+) \+(\d+) lines\]/g;

export function partsOf(e: Pick<ChatEntry, 'text' | 'pastes'>): Part[] {
  const text = e.text ?? '';
  const out: Part[] = [];
  let at = 0;
  for (const m of e.pastes ? text.matchAll(MARK) : []) {
    const paste = e.pastes![Number(m[1]) - 1];
    if (!paste) continue;
    if (m.index > at) out.push({ text: text.slice(at, m.index) });
    out.push({ paste, lines: Number(m[2]) });
    at = m.index + m[0].length;
  }
  if (at < text.length) out.push({ text: text.slice(at) });
  return out;
}

/** A folded paste is a block of its own, so the line break next to it is not drawn. */
export const beside = (text: string, first: boolean, last: boolean) => text.slice(!first && text.startsWith('\n') ? 1 : 0, !last && text.endsWith('\n') ? -1 : undefined);

export const fullText = (e: Pick<ChatEntry, 'text' | 'pastes'>): string =>
  partsOf(e)
    .map((p) => ('paste' in p ? p.paste.text : p.text))
    .join('');
