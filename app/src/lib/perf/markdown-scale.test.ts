import { describe, expect, it } from 'vitest';
import { GrowingMarkdown, parseMarkdown, parseMarkdownCached, PARSED_CHARS, parsed } from '../chat/markdown';
import { miniDiff } from '../chat/tools';
import { findPaths } from '../files';
import { expectLinear, expectLinearCpu } from './work';

function section(i: number): string {
  return [
    `## Step ${i}`,
    '',
    `I looked at \`src/lib/mod${i}.ts\` and **the reducer** in src/app/file${i}.json, then ran the _tests_ again, also \`docs/J3 modifications ${i}.pdf\` and \`not a path ${i}\`.`,
    `See [the docs](https://example.com/d/${i}) and https://example.com/x/${i} for ~~old~~ new notes.`,
    '',
    `- first item with \`code\` and **bold**`,
    `- second item mentions notes/run${i}.log:12`,
    `1. ordered one`,
    `2. ordered two`,
    '',
    '> a quoted remark',
    '',
    '| file | lines |',
    '| --- | --- |',
    `| a${i}.md | ${i} |`,
    `| b${i}.txt | ${i * 2} |`,
    '',
    '```ts',
    `const x${i} = await load(${i});`,
    'return x;',
    '```',
    '',
    '---',
    '',
  ].join('\n');
}

const transcript = (n: number) => Array.from({ length: n }, (_, i) => section(i)).join('\n');

describe('chat markdown rendering cost', () => {
  it('parses a long transcript in work linear to its length', () => {
    const small = transcript(20);
    const big = transcript(200);
    expect(parseMarkdown(big).length).toBe(parseMarkdown(small).length * 10);
    expectLinear(() => () => void parseMarkdown(small), () => () => void parseMarkdown(big));
  });

  it('parses a long transcript in cpu time linear to its length', () => {
    const small = transcript(20);
    const big = transcript(200);
    expectLinearCpu(() => void parseMarkdown(small), () => void parseMarkdown(big));
  });

  it('a long single paragraph stays linear', () => {
    const para = (n: number) => Array.from({ length: n }, (_, i) => `word${i % 9} **b${i % 7}** in \`x${i % 5}\` see a/b${i % 3}.md`).join(' ');
    const small = para(200);
    const big = para(2000);
    expectLinear(() => () => void parseMarkdown(small), () => () => void parseMarkdown(big));
    expectLinearCpu(() => void parseMarkdown(small), () => void parseMarkdown(big));
  });

  it('unclosed emphasis markers do not rescan the rest of the line', () => {
    const line = (n: number) => Array.from({ length: n }, (_, i) => `**a${i % 9} __b ~~c *d _e`).join(' ');
    const small = line(100);
    const big = line(1000);
    expectLinear(() => () => void parseMarkdown(small), () => () => void parseMarkdown(big));
    expectLinearCpu(() => void parseMarkdown(small), () => void parseMarkdown(big));
  });

  it('long identifiers do not blow up path detection', () => {
    const word = (n: number) => `fixed in ${'4b825dc642cb6eb9a060e54bf8d69288fbee4904'.slice(0, n)} today`;
    expectLinear(() => () => void findPaths(word(12)), () => () => void findPaths(word(24)), 2);
    expectLinearCpu(() => void findPaths(word(12)), () => void findPaths(word(24)));
  });

  it('a long dotless token is skipped before the path regex scans it', () => {
    const token = (n: number) => `see ${'ab/'.repeat(n / 3)} end`;
    const plain = (n: number) => `see ${'a'.repeat(n)} end`;
    for (const make of [token, plain]) {
      expect(findPaths(make(990))).toEqual([]);
      expectLinear(() => () => void findPaths(make(99)), () => () => void findPaths(make(990)));
      expectLinearCpu(() => void findPaths(make(99)), () => void findPaths(make(990)));
    }
  });

  it('spaced path tails scale linearly with the number of paths', () => {
    const line = (n: number) => Array.from({ length: n }, (_, i) => `docs/d${i % 9} file${i % 7}.pdf`).join(' ');
    const small = line(200);
    const big = line(2000);
    expect(findPaths(small)).toEqual([]);
    expectLinear(() => () => void findPaths(small), () => () => void findPaths(big));
    expectLinearCpu(() => void findPaths(small), () => void findPaths(big));
  });

  const spaces = (n: number) => ' '.repeat(n);
  it.each<[string, (n: number) => string]>([
    ['a heading full of spaces', (n) => `# a${spaces(n)}b`],
    ['a heading full of hashes', (n) => `# ${'# '.repeat(n)}b`],
    ['open brackets', (n) => '['.repeat(n)],
    ['open brackets before a broken link', (n) => `${'['.repeat(n)}](`],
    ['links that never close', (n) => '[a]('.repeat(n)],
    ['a table row full of spaces', (n) => `a|${spaces(n)}b\n--|--\nc${spaces(n)}|d`],
    ['a table rule full of spaces', (n) => `a|b\n${spaces(n)}x\n--${spaces(n)}x|`],
  ])('parses %s in linear time', (_, make) => {
    const small = make(2000);
    const big = make(20000);
    expectLinearCpu(() => void parseMarkdown(small), () => void parseMarkdown(big));
  });

  it('keeps no parsed copy of a message that is being written, and a bounded weight for all of them', () => {
    parsed.clear();
    const text = transcript(20);
    const message = new GrowingMarkdown();
    message.parse(text.slice(0, 100));
    expect(parsed.weight).toBe(100);
    for (let n = 200; n < text.length; n += 100) {
      message.parse(text.slice(0, n));
      expect(parsed.size).toBe(0);
    }
    const big = 'word '.repeat(200_000);
    for (let i = 0; i < 6; i++) parseMarkdownCached(`${i} ${big}`);
    expect(parsed.weight).toBeLessThanOrEqual(PARSED_CHARS);
    expect(parseMarkdownCached(`5 ${big}`)).toBe(parseMarkdownCached(`5 ${big}`));
    parsed.clear();
  });

  it('caps the tool diff LCS so huge edits stay linear', () => {
    const text = (n: number) => Array.from({ length: n }, (_, i) => `line ${i} ${i % 3 ? 'same' : 'diff'}`).join('\n');
    const edit = (n: number) => ({ old: text(n), new: text(n).replace(/diff/g, 'changed') });
    const small = edit(1000);
    const big = edit(10000);
    expect(miniDiff(big)!.lines.length).toBe(40);
    expectLinear(() => () => void miniDiff(small), () => () => void miniDiff(big));
    expectLinearCpu(() => void miniDiff(small), () => void miniDiff(big));
  });
});
