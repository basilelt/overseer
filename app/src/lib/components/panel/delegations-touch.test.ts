import { describe, expect, it } from 'vitest';
import { declOf } from '../../../test/css';
import src from './Delegations.svelte?raw';

describe('CSS guard: delegated rows on a phone', () => {
  it('are a full touch target tall', () => {
    expect(declOf(src, ':global(:root.phone) .row', 'min-height')).toBe('var(--touch)');
  });
});

describe('CSS guard: delegated rows line up', () => {
  it('give state and cost fixed columns and hover on a defined token', () => {
    expect(declOf(src, '.state', 'min-width')).toBe('72px');
    expect(declOf(src, '.usd', 'min-width')).toBe('48px');
    expect(declOf(src, '.row:hover', 'background')).toBe('var(--surface-hover)');
  });
});
