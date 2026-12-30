import { describe, expect, it } from 'vitest';
import type { ChatEntry } from '../types';
import { EN_WORDS, lastReply, toSpeech } from './speech-text';

const e = (id: string, kind: ChatEntry['kind'], text?: string): ChatEntry => ({ id, seq: Number(id), rev: 1, at: null, kind, text });

describe('toSpeech', () => {
  it('reads plain prose unchanged', () => {
    expect(toSpeech('All tests pass.')).toBe('All tests pass.');
  });

  it('never reads a code block and says it is on screen', () => {
    const out = toSpeech('Here is the fix:\n```ts\nconst a = 1;\nfoo();\n```\nThat is it.');
    expect(out).not.toMatch(/const|foo/);
    expect(out).toContain('Here is the fix');
    expect(out).toContain(EN_WORDS.code);
  });

  it('handles unterminated fences and tilde fences', () => {
    expect(toSpeech('Run:\n~~~\nrm -rf x\n~~~\nDone.')).not.toContain('rm');
    expect(toSpeech('Start\n```\nnever closed')).not.toContain('never closed');
  });

  it('strips markdown markers, links, headings, lists and tables', () => {
    const out = toSpeech('# Title\n\n- **bold** item\n- see [the docs](https://x.dev/a)\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\nVisit https://example.com now.');
    expect(out).toBe('Title. bold item. see the docs. Visit a link now. There is more on screen.');
  });

  it('keeps short inline code and replaces long paths', () => {
    expect(toSpeech('Edit `main.rs` please.')).toBe('Edit main.rs please.');
    expect(toSpeech('Look at `/very/long/path/to/some/deeply/nested/file.ts` now.')).toBe('Look at a path now.');
  });

  it('cuts long text at a sentence and points to the screen', () => {
    const long = Array.from({ length: 60 }, (_, i) => `Sentence number ${i} is here.`).join(' ');
    const out = toSpeech(long, EN_WORDS, 100);
    expect(out.length).toBeLessThan(160);
    expect(out.endsWith(EN_WORDS.more)).toBe(true);
    const one = toSpeech('word '.repeat(200), EN_WORDS, 50);
    expect(one).toContain(EN_WORDS.more);
  });

  it('returns nothing for a reply that is only code', () => {
    expect(toSpeech('```\nx\n```')).toBe(EN_WORDS.code);
    expect(toSpeech('')).toBe('');
  });
});

describe('toSpeech fences', () => {
  it('keeps a long fence open across a shorter inner fence', () => {
    const out = toSpeech('Look:\n````md\n```ts\nconst a = 1;\n```\n````\nDone.');
    expect(out).not.toContain('const');
    expect(out).toContain('Done.');
  });

  it('treats a one-line fence as code without swallowing the rest', () => {
    const out = toSpeech('Run ```npm i``` first.\nThen restart the server.');
    expect(out).toContain('Then restart the server.');
    expect(out).toContain(EN_WORDS.code);
  });

  it('skips indented code blocks', () => {
    const out = toSpeech('Example:\n\n    rm -rf build\n\nThat is all.');
    expect(out).not.toContain('rm');
    expect(out).toContain('That is all.');
  });
});

describe('lastReply', () => {
  it('returns the last assistant text after the last user message', () => {
    expect(lastReply([e('1', 'user', 'hi'), e('2', 'assistant', 'one'), e('3', 'tool'), e('4', 'assistant', 'two')])).toEqual({ id: '4', text: 'two' });
  });

  it('returns null when the user spoke last or nothing was said', () => {
    expect(lastReply([e('1', 'assistant', 'old'), e('2', 'user', 'new')])).toBeNull();
    expect(lastReply([e('1', 'assistant', '  ')])).toBeNull();
    expect(lastReply([])).toBeNull();
  });
});
