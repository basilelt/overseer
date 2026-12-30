import { describe, expect, it } from 'vitest';
import source from './TerminalPane.svelte?raw';

describe('source guard: terminal input order', () => {
  it('writes to the connection only through the one ordered reply queue', () => {
    const writes = source.split('\n').filter((l) => /\b(io\??|conn)\.write\(/.test(l));
    expect(writes).toEqual(['  const replies = new ReplyQueue((d) => io?.write(d));']);
  });

  it('sends typed special keys, wheel reports, pastes and click moves through it', () => {
    for (const what of ['replies.send(input)', 'replies.send(action.data)', 'replies.send(keys)', 'replies.send(data)', 'replies.send(bracketed(']) expect(source).toContain(what);
  });
});
