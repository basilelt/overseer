import { describe, expect, it } from 'vitest';
import { declOf } from '../../test/css';
import entry from './chat/Entry.svelte?raw';
import acp from '../acp/AcpTab.svelte?raw';
import diff from './panel/DiffView.svelte?raw';
import review from './kanban/ReviewDialog.svelte?raw';
import ext from './extensions/ExtensionsDialog.svelte?raw';
import chip from './system/SystemChip.svelte?raw';

describe('final design pass styling', () => {
  it('keeps the phone copy button hit area clear of the message text', () => {
    expect(declOf(entry, ':global(.phone) .copy::after', 'inset')).toBe('-4px -11px -20px');
  });

  it('makes the ACP phone header controls a full touch target and drops the repeated title', () => {
    expect(declOf(acp, '.phone .mode', 'min-height')).toBe('var(--touch)');
    expect(declOf(acp, '.phone .name', 'display')).toBe('none');
  });

  it('colours side-panel diff syntax with the highlight tokens, not state colours', () => {
    expect(declOf(diff, '.kw', 'color')).toBe('var(--hl-keyword)');
    expect(declOf(diff, '.str', 'color')).toBe('var(--hl-string)');
    expect(declOf(diff, '.num', 'color')).toBe('var(--hl-number)');
  });

  it('lets the review meta row wrap instead of squeezing the open button', () => {
    expect(declOf(review, '.meta', 'flex-wrap')).toBe('wrap');
  });

  it('shows a pending extension approval in the attention ink', () => {
    expect(declOf(ext, '.state.needsApproval', 'color')).toBe('var(--attention-ink)');
  });

  it('puts the full metrics text in the chip tooltip', () => {
    expect(chip).toContain("title={`${st('chip', { host })}: ${text}`}");
  });
});
