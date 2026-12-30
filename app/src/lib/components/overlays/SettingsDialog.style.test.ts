import { describe, expect, it } from 'vitest';
import { declOf } from '../../../test/css';
import src from './SettingsDialog.svelte?raw';

describe('SettingsDialog row styling', () => {
  it('pads rows so two-line rows do not touch, and indents the per-agent switches', () => {
    expect(declOf(src, '.row', 'padding')).toBe('4px 0');
    expect(declOf(src, '.row.nested', 'padding-left')).toBe('16px');
    expect(src).toContain('class="row nested"');
  });
});
