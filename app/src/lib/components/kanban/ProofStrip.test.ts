import { describe, expect, it } from 'vitest';
import { render } from 'svelte/server';
import ProofStrip from './ProofStrip.svelte';
import source from './ProofStrip.svelte?raw';
import review from './ReviewDialog.svelte?raw';
import { declOf } from '../../../test/css';

describe('ProofStrip', () => {
  it('draws nothing until the task has proof, so a review without it gains no row', () => {
    const html = render(ProofStrip, { props: { taskId: 't1' } }).body;
    expect(html).not.toContain('class="proof');
    expect(html).not.toContain('role="dialog"');
  });

  it('sits in the review dialog above the diff', () => {
    expect(review).toMatch(/<ProofStrip taskId=\{task\.id\} \/>\s*\{#if !reviewable\}/);
  });

  it('is the tour target, scrolls its thumbnails sideways and keeps the full size on screen', () => {
    expect(source).toContain('data-tour="visual-proof"');
    expect(declOf(source, '.row', 'overflow-x')).toBe('auto');
    expect(declOf(source, '.media img', 'max-width')).toBe('100%');
    expect(declOf(source, '.veil', 'position')).toBe('fixed');
  });

  it('warns once, in the attention colour, when a private repository would hide the images', () => {
    expect(source).toContain("got.privateRepo === true");
    expect(source).toMatch(/\{#if privateRepo\}\s*<p class="warn" role="status">/);
    expect(source).toContain("t('proofs.privateRepo')");
    expect(declOf(source, '.warn', 'color')).toBe('var(--attention-ink)');
  });

  it('closes the full size on Escape before the dialog under it can', () => {
    expect(source).toContain('onkeydowncapture={onKey}');
    expect(source).toMatch(/e\.stopPropagation\(\);\s*e\.preventDefault\(\);\s*open = null/);
  });

  it('loads a thumbnail only when it scrolls into view', () => {
    expect(source).toContain("use:seen={() => p.kind === 'image' && fetchFile(p, true)}");
  });

  it('draws small thumbnails and loads the full file only when one is opened', () => {
    expect(source).toContain('loadProofFile(call, base(taskId), p, thumb)');
    expect(source).toContain('void fetchFile(p, false, true);');
    expect(source.match(/fetchFile\(p, false/g)?.length).toBe(1);
  });

  it('asks twice before deleting a proof and dims the page behind the image', () => {
    expect(source).toContain('if (busy || !armed.press()) return;');
    expect(source).toContain("t(armed.armed ? 'proofs.deleteConfirm' : 'proofs.delete')");
    expect(declOf(source, '.veil', 'background')).toContain('var(--black)');
  });
});
