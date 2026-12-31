import { filePath, findPaths } from '../files';
import { Lru } from '../lru';
import { escapeHtml } from '../review/highlight';

export type Block =
  | { type: 'p'; html: string }
  | { type: 'h'; level: number; html: string }
  | { type: 'list'; ordered: boolean; start: number; items: string[] }
  | { type: 'quote'; html: string }
  | { type: 'code'; lang: string; code: string }
  | { type: 'hr' }
  | { type: 'table'; head: string[]; rows: string[][] };

const SAFE_URL = /^(https?:\/\/|mailto:)[^\s"'<>]+$/i;

function emphasis(s: string): string {
  return s
    .replace(/\*\*(?=\S)((?:[^*]|\*(?!\*))*?\S)\*\*/g, '<strong>$1</strong>')
    .replace(/__(?=\S)((?:[^_]|_(?!_))*?\S)__/g, '<strong>$1</strong>')
    .replace(/(^|[^*\w])\*(?=\S)([^*]*?\S)\*(?!\*)/g, '$1<em>$2</em>')
    .replace(/(^|[^_\w])_(?=\S)([^_]*?\S)_(?![_\w])/g, '$1<em>$2</em>')
    .replace(/~~(?=\S)((?:[^~]|~(?!~))*?\S)~~/g, '<del>$1</del>');
}

function fileLink(path: string, html: string): string {
  return `<a class="file-link" data-file="${escapeHtml(path)}">${html}</a>`;
}

function prose(s: string): string {
  const files: string[] = [];
  let out = '';
  let last = 0;
  for (const m of findPaths(s)) {
    out += `${s.slice(last, m.start)}\u0000${files.length}\u0000`;
    files.push(fileLink(m.path, escapeHtml(s.slice(m.start, m.end))));
    last = m.end;
  }
  return emphasis(escapeHtml(out + s.slice(last))).replace(/\u0000(\d+)\u0000/g, (_, i) => files[+i] ?? '');
}

function* spans(text: string): Generator<{ at: number; end: number; label: string; url: string }> {
  const re = /\[|https?:\/\/[^\s<>()\u0001]+[^\s<>().,;:!?'"\u0001]/g;
  const LABEL_END = /[\]\n]/g;
  const URL_END = /[)\s\u0001]/g;
  // Every candidate up to a stop shares it, so each stop is looked for once and the scan stays linear.
  const next = (stop: RegExp, from: number, last: number) => {
    if (last >= from) return last;
    stop.lastIndex = from;
    return stop.exec(text)?.index ?? text.length;
  };
  let labelEnd = -1;
  let urlEnd = -1;
  for (let m = re.exec(text); m; m = re.exec(text)) {
    if (m[0] !== '[') {
      yield { at: m.index, end: re.lastIndex, label: m[0], url: m[0] };
      continue;
    }
    labelEnd = next(LABEL_END, m.index + 1, labelEnd);
    if (labelEnd === m.index + 1 || !text.startsWith('](', labelEnd)) continue;
    const from = labelEnd + 2;
    urlEnd = next(URL_END, from, urlEnd);
    if (urlEnd === from || text[urlEnd] !== ')') continue;
    yield { at: m.index, end: urlEnd + 1, label: text.slice(m.index + 1, labelEnd), url: text.slice(from, urlEnd) };
    re.lastIndex = urlEnd + 1;
  }
}

function links(text: string): string {
  const out: string[] = [];
  let last = 0;
  for (const { at, end, label, url } of spans(text)) {
    out.push(prose(text.slice(last, at)));
    if (SAFE_URL.test(url)) out.push(`<a href="${escapeHtml(url)}" target="_blank" rel="noopener noreferrer">${emphasis(escapeHtml(label))}</a>`);
    else out.push(emphasis(escapeHtml(text.slice(at, end))));
    last = end;
  }
  out.push(prose(text.slice(last)));
  return out.join('');
}

export function inline(text: string): string {
  const codes: string[] = [];
  let rest = '';
  let i = 0;
  while (i < text.length) {
    const tick = text.indexOf('`', i);
    if (tick < 0) break;
    let run = 1;
    while (text[tick + run] === '`') run++;
    const fence = '`'.repeat(run);
    const end = text.indexOf(fence, tick + run);
    if (end < 0) break;
    rest += `${text.slice(i, tick).replaceAll('\u0001', '')}\u0001${codes.length}\u0001`;
    const code = text.slice(tick + run, end).replace(/^ (.*) $/, '$1');
    const path = filePath(code);
    const html = `<code>${escapeHtml(code)}</code>`;
    codes.push(path ? fileLink(path, html) : html);
    i = end + run;
  }
  rest += text.slice(i).replaceAll('\u0001', '');
  if (!codes.length) return links(rest);
  return links(rest).replace(/\u0001(\d+)\u0001/g, (_, n) => codes[+n] ?? '');
}

const FENCE = /^ {0,3}(`{3,}|~{3,})\s*([\w+#.-]*)/;
const HEADING = /^ {0,3}(#{1,6})(?=\s)/;
const BULLET = /^\s*([-*+]|\d{1,9}[.)])\s+(.*)$/;
const HR = /^ {0,3}([-*_])(\s*\1){2,}\s*$/;
const EOL = /\r\n?|\n/g;
const RULE_CELL = /^:?-{2,}:?$/;

function columns(line: string): string[] {
  let row = line.trim();
  if (row.length > 1 && row.startsWith('|')) row = row.slice(1);
  if (row.length > 1 && row.endsWith('|')) row = row.slice(0, -1);
  return row.split('|').map((c) => c.trim());
}

const cells = (line: string): string[] => columns(line).map(inline);
const isRule = (line: string): boolean => columns(line).every((c) => RULE_CELL.test(c));

function headingText(rest: string): string {
  const text = rest.trim();
  let end = text.length;
  while (text[end - 1] === '#') end--;
  return text.slice(0, end).trimEnd();
}

type Open =
  | { type: 'p'; html: string[] }
  | { type: 'quote'; html: string[] }
  | { type: 'code'; lang: string; close: RegExp; lines: string[] }
  | { type: 'list'; ordered: boolean; start: number; items: string[]; item: string[] }
  | { type: 'table'; head: string[]; rows: string[][]; rule: boolean };

function closed(o: Open): Block {
  switch (o.type) {
    case 'code':
      return { type: 'code', lang: o.lang, code: o.lines.join('\n') };
    case 'list':
      return { type: 'list', ordered: o.ordered, start: o.start, items: [...o.items, o.item.join('<br>')] };
    case 'table':
      return { type: 'table', head: o.head, rows: o.rows };
    default:
      return { type: o.type, html: o.html.join('<br>') };
  }
}

function copied(o: Open): Open {
  switch (o.type) {
    case 'code':
      return { ...o, lines: [...o.lines] };
    case 'list':
      return { ...o, items: [...o.items], item: [...o.item] };
    case 'table':
      return { ...o, rows: [...o.rows] };
    default:
      return { ...o, html: [...o.html] };
  }
}

/** Reads one line at a time and looks at most one line ahead, so a text that grows goes on from where it was. */
class Parser {
  constructor(
    private blocks: Block[] = [],
    private open: Open | null = null,
  ) {}

  copy(): Parser {
    return new Parser([...this.blocks], this.open && copied(this.open));
  }

  end(): Block[] {
    this.close();
    return this.blocks;
  }

  private close() {
    if (this.open) this.blocks.push(closed(this.open));
    this.open = null;
  }

  private goesOn(line: string): boolean {
    const o = this.open;
    if (o?.type === 'code') {
      if (o.close.test(line)) this.close();
      else o.lines.push(line);
      return true;
    }
    if (o?.type === 'table') {
      if (o.rule) o.rule = false;
      else if (line.includes('|') && line.trim()) o.rows.push(cells(line));
      else return false;
      return true;
    }
    if (o?.type === 'quote') {
      if (!/^\s*>/.test(line)) return false;
      o.html.push(inline(line.replace(/^\s*>\s?/, '')));
      return true;
    }
    if (o?.type === 'list') {
      const n = line.match(BULLET);
      if (n) {
        o.items.push(o.item.join('<br>'));
        o.item = [inline(n[2])];
      } else if (line.trim() && /^\s+/.test(line)) o.item.push(inline(line.trim()));
      else return false;
      return true;
    }
    return false;
  }

  read(line: string, next: string | undefined) {
    if (this.goesOn(line)) return;
    if (this.open?.type !== 'p') this.close();
    const fence = line.match(FENCE);
    if (fence) {
      this.close();
      const close = new RegExp(`^ {0,3}${fence[1][0]}{${fence[1].length},}\\s*$`);
      this.open = { type: 'code', lang: fence[2].toLowerCase(), close, lines: [] };
      return;
    }
    if (!line.trim()) return this.close();
    const h = line.match(HEADING);
    if (h) {
      this.close();
      this.blocks.push({ type: 'h', level: h[1].length, html: inline(headingText(line.slice(h[0].length))) });
      return;
    }
    if (HR.test(line)) {
      this.close();
      this.blocks.push({ type: 'hr' });
      return;
    }
    if (line.includes('|') && next !== undefined && isRule(next)) {
      this.close();
      this.open = { type: 'table', head: cells(line), rows: [], rule: true };
      return;
    }
    if (/^\s*>/.test(line)) {
      this.close();
      this.open = { type: 'quote', html: [] };
      this.goesOn(line);
      return;
    }
    const b = this.open ? null : line.match(BULLET);
    if (b) {
      const ordered = /\d/.test(b[1]);
      this.open = { type: 'list', ordered, start: ordered ? parseInt(b[1], 10) : 1, items: [], item: [inline(b[2])] };
      return;
    }
    if (this.open?.type === 'p') this.open.html.push(inline(line.trim()));
    else this.open = { type: 'p', html: [inline(line.trim())] };
  }
}

export function parseMarkdown(src: string): Block[] {
  const lines = src.split(EOL);
  const p = new Parser();
  for (let i = 0; i < lines.length; i++) p.read(lines[i], lines[i + 1]);
  return p.end();
}

export const PARSED_CHARS = 4_000_000;
export const parsed = new Lru<string, { blocks: Block[]; chars: number }>(400, PARSED_CHARS, (v) => v.chars);

export function parseMarkdownCached(src: string): Block[] {
  const hit = parsed.get(src);
  if (hit) return hit.blocks;
  const blocks = parseMarkdown(src);
  parsed.set(src, { blocks, chars: src.length });
  return blocks;
}

/** Parses a text that grows at its end, as a streamed reply does: only its last two lines are read again. */
export class GrowingMarkdown {
  read = 0;
  private src = '';
  private at = 0;
  private cached = false;
  private done = new Parser();

  parse(src: string): Block[] {
    const before = this.src;
    const grew = before !== '' && src.length > before.length && src.startsWith(before);
    this.src = src;
    if (!grew) {
      this.at = 0;
      this.done = new Parser();
      this.cached = true;
      return parseMarkdownCached(src);
    }
    if (this.cached) parsed.delete(before);
    this.cached = false;
    const tail = src.slice(this.at);
    const lines: string[] = [];
    const starts = [0];
    for (const m of tail.matchAll(EOL)) {
      lines.push(tail.slice(starts[starts.length - 1], m.index));
      starts.push(m.index + m[0].length);
    }
    lines.push(tail.slice(starts[starts.length - 1]));
    this.read += tail.length;
    const settled = Math.max(0, lines.length - 2);
    for (let i = 0; i < settled; i++) this.done.read(lines[i], lines[i + 1]);
    this.at += starts[settled];
    const rest = this.done.copy();
    for (let i = settled; i < lines.length; i++) rest.read(lines[i], lines[i + 1]);
    return rest.end();
  }
}
