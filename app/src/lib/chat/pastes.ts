import type { ChatEntry } from '../types';

export type Pastes = NonNullable<ChatEntry['pastes']>;
export type Part = { text: string } | { paste: Pastes[number] };

export function partsOf(e: Pick<ChatEntry, 'text' | 'pastes'>): Part[] {
  const text = e.text ?? '';
  const out: Part[] = [];
  let at = 0;
  e.pastes?.forEach((paste, i) => {
    if (paste.at > at) out.push({ text: text.slice(at, paste.at) });
    out.push({ paste });
    at = paste.at + mark(i + 1, paste.lines).length;
  });
  if (at < text.length) out.push({ text: text.slice(at) });
  return out;
}

/** What the daemon writes where a long paste was. */
export const mark = (n: number, lines: number) => `[Pasted text #${n} +${lines} lines]`;

/** A folded paste is a block of its own, so the line break next to it is not drawn. */
export const beside = (text: string, first: boolean, last: boolean) => text.slice(!first && text.startsWith('\n') ? 1 : 0, !last && text.endsWith('\n') ? -1 : undefined);

export const fullText = (e: Pick<ChatEntry, 'text' | 'pastes'>): string =>
  partsOf(e)
    .map((p) => ('paste' in p ? p.paste.text : p.text))
    .join('');
