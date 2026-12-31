import { describe, expect, it } from 'vitest';
import { render } from 'svelte/server';
import ProofStrip from './ProofStrip.svelte';
import source from './ProofStrip.svelte?raw';
import { declOf } from '../../../test/css';

describe('ProofStrip', () => {
  it('draws nothing until the task has proof, so a review without it gains no row', () => {
    const html = render(ProofStrip, { props: { taskId: 't1' } }).body;
    expect(html).not.toContain('class="proof');
    expect(html).not.toContain('role="dialog"');
  });
});

describe('CSS guard: ProofStrip', () => {
  it('scrolls its thumbnails sideways and keeps the full size on screen', () => {
    expect(declOf(source, '.row', 'overflow-x')).toBe('auto');
    expect(declOf(source, '.media img', 'max-width')).toBe('100%');
    expect(declOf(source, '.veil', 'position')).toBe('fixed');
    expect(declOf(source, '.veil', 'background')).toContain('var(--black)');
  });

  it('warns in the attention colour', () => {
    expect(declOf(source, '.warn', 'color')).toBe('var(--attention-ink)');
  });
});
