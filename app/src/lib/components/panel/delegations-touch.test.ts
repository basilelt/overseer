import { describe, expect, it } from 'vitest';
import { declOf } from '../../../test/css';
import src from './Delegations.svelte?raw';

describe('CSS guard: delegated rows on a phone', () => {
  it('are a full touch target tall', () => {
    expect(declOf(src, ':global(:root.phone) .row', 'min-height')).toBe('var(--touch)');
  });
});
