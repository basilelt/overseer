import type { ChatEntry } from '../types';

export const MAX_SPOKEN = 420;

export interface SpokenWords {
  code: string;
  more: string;
}

export const EN_WORDS: SpokenWords = { code: 'I included some code on screen.', more: 'There is more on screen.' };

export function toSpeech(markdown: string, words: SpokenWords = EN_WORDS, max = MAX_SPOKEN): string {
  let code = false;
  let tables = false;
  const lines: string[] = [];
  let fence = '';
  for (const raw of markdown.split('\n')) {
    const m = /^\s*(`{3,}|~{3,})(.*)$/.exec(raw);
    if (fence) {
      const close = /^\s*(`{3,}|~{3,})\s*$/.exec(raw);
      if (close && close[1][0] === fence[0] && close[1].length >= fence.length) fence = '';
      continue;
    }
    if (m) {
      code = true;
      if (!m[2].includes(m[1])) fence = m[1];
      continue;
    }
    if (/^( {4}|\t)\S/.test(raw) && (lines.length === 0 || lines[lines.length - 1].trim() === '')) {
      code = true;
      continue;
    }
    if (/^\s*\|.*\|\s*$/.test(raw) || (/^\s*[-:| ]{3,}$/.test(raw) && raw.includes('|'))) {
      tables = true;
      continue;
    }
    lines.push(raw.replace(/`{3,}[^`]*`{3,}/g, () => ((code = true), '')));
  }
  const body = lines
    .join('\n')
    .replace(/!\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/\[([^\]]+)\]\([^)]*\)/g, '$1')
    .replace(/<[^>\n]+>/g, ' ')
    .replace(/https?:\/\/\S+/g, 'a link')
    .replace(/`([^`]+)`/g, (_, c: string) => (/[\\/]/.test(c) && c.length > 24 ? 'a path' : c))
    .replace(/^\s{0,3}#{1,6}\s+/gm, '')
    .replace(/^\s*>\s?/gm, '')
    .replace(/^\s*(?:[-*+]|\d+[.)])\s+/gm, '')
    .replace(/(\*\*|__|\*|_|~~)(\S(?:.*?\S)?)\1/g, '$2')
    .replace(/[ \t]+/g, ' ');
  const sentences = body
    .split(/\n{2,}|\n/)
    .map((p) => p.trim())
    .filter(Boolean)
    .join('. ')
    .replace(/([.!?])\.\s/g, '$1 ')
    .replace(/\s+/g, ' ')
    .trim();
  const parts = sentences.match(/.+?(?:[.!?]+(?=\s)|$)\s*/g) ?? [];
  let out = '';
  let cut = false;
  for (const p of parts) {
    if (out && out.length + p.length > max) {
      cut = true;
      break;
    }
    out += p;
  }
  out = out.trim();
  if (out.length > max) {
    out = out.slice(0, max).replace(/\s+\S*$/, '').trim();
    cut = true;
  }
  const tail = [code ? words.code : '', cut || tables ? words.more : ''].filter(Boolean).join(' ');
  return [out, tail].filter(Boolean).join(' ');
}

export function lastReply(entries: ChatEntry[]): { id: string; text: string } | null {
  for (let i = entries.length - 1; i >= 0; i--) {
    const e = entries[i];
    if (e.kind === 'user') return null;
    if (e.kind === 'assistant' && e.text?.trim()) return { id: e.id, text: e.text };
  }
  return null;
}
