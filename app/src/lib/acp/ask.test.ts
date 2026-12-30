import { describe, expect, it } from 'vitest';
import { askDetails } from './ask';
import { EMPTY_VIEW, reduce } from './reduce';
import type { AcpToolCall } from './types';

const call = (c: Partial<AcpToolCall>): AcpToolCall => ({ toolCallId: 'c', ...c });

describe('what a permission request asks for', () => {
  it('gives the whole command, its folder and the other arguments', () => {
    const command = `rm -rf ${Array.from({ length: 5000 }, (_, i) => `dir${i}`).join(' ')}`;
    const d = askDetails(call({ rawInput: { command, cwd: '/srv/app', timeout: 5, env: { A: '1' } } }), undefined, 'Clean up');
    expect(d).toMatchObject({ title: 'Clean up', command, cwd: '/srv/app', cut: false, empty: false });
    expect(d.args).toContain('timeout: 5');
    expect(d.args).toContain('"A": "1"');
  });

  it('quotes the words of a command given as a list', () => {
    expect(askDetails(call({ rawInput: { command: ['bash', '-lc', "echo 'a' && ls"] } }), undefined, '').command).toBe(`bash -lc 'echo '\\''a'\\'' && ls'`);
  });

  it('lists every file, with the change where there is one', () => {
    const d = askDetails(
      call({
        content: [
          { type: 'diff', path: '/a.ts', oldText: 'x\n', newText: 'y\n' },
          { type: 'diff', path: '/b.ts', oldText: null, newText: 'new\n' },
        ],
        locations: [{ path: '/a.ts' }, { path: '/c.ts' }],
        rawInput: { file_path: '/a.ts', old_string: 'x\n', new_string: 'y\n' },
      }),
      undefined,
      'Edit',
    );
    expect(d.files.map((f) => f.path)).toEqual(['/a.ts', '/b.ts', '/c.ts']);
    expect(d.files[0].runs).toEqual([
      { kind: 'del', text: '- x' },
      { kind: 'add', text: '+ y' },
    ]);
    expect(d.args).toBe('');
  });

  it('shows an argument that differs from the change', () => {
    const d = askDetails(call({ content: [{ type: 'diff', path: '/a.ts', oldText: 'x', newText: 'y' }], rawInput: { file_path: '/b.ts' } }), undefined, '');
    expect(d.args).toBe('file_path: /b.ts');
  });

  it('keeps a diff of any length whole', () => {
    const text = Array.from({ length: 900 }, (_, i) => `line ${i}`).join('\n');
    const d = askDetails(call({ content: [{ type: 'diff', path: '/a', oldText: '', newText: text }] }), undefined, '');
    expect(d.files[0].runs).toHaveLength(1);
    expect(d.files[0].runs[0].text.split('\n')).toHaveLength(900);
  });

  it('takes what the request leaves out from the tool call it is about', () => {
    const d = askDetails(call({ title: 'Run' }), call({ rawInput: { command: 'make' } }), 'Run');
    expect(d).toMatchObject({ command: 'make', empty: false, cut: false });
    expect(askDetails(call({ rawInput: { command: 'mine' } }), call({ rawInput: { command: 'other' } }), '').command).toBe('mine');
    expect(askDetails(call({ rawInput: {}, content: [] }), call({ rawInput: { command: 'make' } }), '').command).toBe('make');
  });

  it('says when the only copy was shortened', () => {
    const known = (u: object) => {
      const v = reduce(EMPTY_VIEW, [{ seq: 1, t: 'update', update: { sessionUpdate: 'tool_call', toolCallId: 'c', ...u } }]);
      const b = v.blocks[0];
      return b.kind === 'tool' ? b.call : undefined;
    };
    const cut = (u: object) => askDetails(call({}), known(u), '').cut;
    expect(cut({ rawInput: { command: 'x'.repeat(30_000) } })).toBe(true);
    expect(cut({ rawInput: { a: { b: { c: { d: { e: { f: 1 } } } } } } })).toBe(true);
    expect(cut({ content: Array.from({ length: 12 }, () => ({ type: 'diff', path: '/a', newText: 'y'.repeat(19_000) })) })).toBe(true);
    expect(cut({ locations: Array.from({ length: 30 }, (_, i) => ({ path: `/f${i}` })) })).toBe(true);
    expect(cut({ rawInput: { command: 'ls' }, locations: [{ path: '/a' }] })).toBe(false);
    expect(askDetails(call({ rawInput: { command: 'x'.repeat(30_000) } }), undefined, '')).toMatchObject({ cut: false });
  });

  it('does not repeat a title that is the command', () => {
    expect(askDetails(call({ rawInput: { command: 'ls -la' } }), undefined, '`ls -la`').title).toBe('');
  });

  it('reports a request without details as empty', () => {
    expect(askDetails(undefined, undefined, 'Trust me')).toMatchObject({ empty: true, title: 'Trust me' });
    expect(askDetails(call({ rawInput: {} }), undefined, '').empty).toBe(true);
    expect(askDetails(call({}), undefined, '', 'The plan').empty).toBe(false);
  });

  it('survives malformed fields', () => {
    for (const bad of [{ content: 'x' }, { content: [null, { type: 'diff' }] }, { locations: { a: 1 } }, { rawInput: ['a'] }, { rawInput: 'text' }, { rawInput: 4 }]) expect(() => askDetails({ toolCallId: 'c', ...bad } as never, undefined, '')).not.toThrow();
    expect(askDetails(call({ rawInput: 'text' }), undefined, '').args).toBe('text');
  });
});
