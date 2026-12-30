import { beforeAll, describe, expect, it } from 'vitest';
import { render } from 'svelte/server';
import type { Component } from 'svelte';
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
