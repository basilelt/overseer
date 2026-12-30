import { describe, expect, it } from 'vitest';
import { declOf } from '../../test/css';
import css from '../../app.css?raw';

describe('CSS guard: native Android insets', () => {
  it('pads the wide layout by the system bars the Android shell reported', () => {
    expect(declOf(css, ':root.native-insets:not(.phone) #app', 'padding')).toBe('var(--safe-top) var(--safe-right) var(--safe-bottom) var(--safe-left)');
  });
});
