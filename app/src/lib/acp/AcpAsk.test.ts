import { beforeAll, describe, expect, it } from 'vitest';
import { render } from 'svelte/server';
import type { Component } from 'svelte';
import { readFileSync } from 'node:fs';
import type { Block } from './reduce';

type Ask = Extract<Block, { kind: 'permission' }>;
let AcpAsk: Component<{ ask: Ask; title: string; busy?: boolean; onanswer: (o: string | null) => void }>;

beforeAll(async () => {
  AcpAsk = (await import('./AcpAsk.svelte')).default as never;
}, 60_000);

const options = [
  { optionId: 'allow', name: 'Allow once', kind: 'allow_once' },
  { optionId: 'always', name: 'Always allow', kind: 'allow_always' },
  { optionId: 'deny', name: 'Deny', kind: 'reject_once' },
];
const ask = (outcome?: Ask['outcome']): Ask => ({ id: 'perm-p1', seq: 1, kind: 'permission', reqId: 'p1', options, outcome });
const html = (a: Ask, busy = false) => render(AcpAsk, { props: { ask: a, title: 'Edit file', busy, onanswer: () => {} } }).body;

describe('permission card', () => {
  it('shows one button per offered option plus a cancel button, the allow-once one as primary', () => {
    const h = html(ask());
    for (const o of options) expect(h).toContain(`data-option="${o.optionId}"`);
    expect(h).toContain('data-cancel');
    expect(h).toContain('Permission needed');
    expect(h).toContain('Edit file');
    expect(h).toMatch(/class="btn[^"]* primary[^"]*"[^>]*data-option="allow"/);
    expect(h).not.toMatch(/class="btn[^"]* primary[^"]*"[^>]*data-option="(deny|always)"/);
  });

  it('shows the plan the agent asks to approve', () => {
    const a = { ...ask(), toolCall: { toolCallId: 'c', kind: 'switch_mode', title: 'Approve Plan', content: [{ type: 'content' as const, content: { type: 'text', text: '# The plan\n\n1. Do it' } }] } };
    const h = html(a);
    expect(h).toContain('data-plan');
    expect(h).toContain('The plan');
  });

  it('falls back to the plan in the raw input and shows none for other requests', () => {
    expect(html({ ...ask(), toolCall: { toolCallId: 'c', kind: 'switch_mode', rawInput: { plan: 'Raw plan' } } })).toContain('Raw plan');
    expect(html({ ...ask(), toolCall: { toolCallId: 'c', kind: 'edit', content: [{ type: 'content', content: { type: 'text', text: 'x' } }] } })).not.toContain('data-plan');
    expect(html(ask())).not.toContain('data-plan');
  });

  it('survives malformed tool call content', () => {
    for (const content of [[{ type: 'content' }], [null], 'str', { a: 1 }]) {
      expect(() => html({ ...ask(), toolCall: { toolCallId: 'c', kind: 'switch_mode', content } as never })).not.toThrow();
    }
  });

  it('disables the buttons while an answer is in flight', () => {
    expect(html(ask(), true)).toMatch(/disabled[^>]*data-option="allow"/);
  });

  it('summarizes an allowed, denied and cancelled request without buttons', () => {
    expect(html(ask({ outcome: 'selected', optionId: 'allow' }))).toContain('Allowed: Allow once');
    expect(html(ask({ outcome: 'selected', optionId: 'deny' }))).toContain('Denied: Deny');
    const c = html(ask({ outcome: 'cancelled' }));
    expect(c).toContain('Cancelled');
    expect(c).not.toContain('data-option');
  });
});

describe('what the permission card shows', () => {
  const full = (toolCall: object) => html({ ...ask(), toolCall: { toolCallId: 'c', ...toolCall } } as never).split('<!--').map((p, i) => (i ? p.slice(p.indexOf('-->') + 3) : p)).join('');

  it('shows the whole command, its folder and every file above the buttons', () => {
    const command = `rm -rf ${'x/'.repeat(4000)}end`;
    const h = full({ rawInput: { command, cwd: '/srv' }, content: [{ type: 'diff', path: '/a.ts', oldText: 'o', newText: 'n' }, { type: 'diff', path: '/b.ts', newText: 'n' }], locations: [{ path: '/c.ts' }] });
    expect(h).toContain(command);
    for (const p of ['In /srv', '/a.ts', '/b.ts', '/c.ts', '- o', '+ n']) expect(h).toContain(p);
    expect(h.indexOf('data-details')).toBeLessThan(h.indexOf('data-option'));
  });

  it('marks the title as the words of the agent', () => {
    expect(full({ rawInput: { command: 'ls' } })).toMatch(/The agent says<\/span> Edit file/);
  });

  it('says so when the agent gave no details', () => {
    expect(full({})).toContain('gave no details');
    expect(html(ask())).toContain('gave no details');
    expect(full({ rawInput: { command: 'ls' } })).not.toContain('gave no details');
  });

  it('escapes what it shows', () => {
    expect(full({ rawInput: { command: '<img src=x>' } })).not.toContain('<img');
  });
});

describe('permission card on a phone', () => {
  it('centres the label of the stretched touch buttons', () => {
    const src = readFileSync(new URL('./AcpAsk.svelte', import.meta.url), 'utf8');
    const rule = src.match(/:global\(\.phone\) \.opts \.btn \{([^}]*)\}/)?.[1] ?? '';
    expect(rule).toContain('min-height: 44px');
    expect(rule).toContain('justify-content: center');
  });
});
