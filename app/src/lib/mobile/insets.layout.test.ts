import { describe, expect, it } from 'vitest';
import { declOf } from '../../test/css';
import css from '../../app.css?raw';

describe('CSS guard: native Android insets', () => {
  it('pads the wide layout by the system bars the Android shell reported', () => {
    expect(declOf(css, ':root:not(.phone) #app', 'padding')).toBe('var(--safe-top, 0px) var(--safe-right, 0px) var(--safe-bottom, 0px) var(--safe-left, 0px)');
  });

  it('reads the insets through --safe-*, the only ones that are right on Android', () => {
    const files = import.meta.glob<string>('../**/*.svelte', { query: '?raw', import: 'default', eager: true });
    const raw = Object.entries(files).filter(([, text]) => /(?<!var\(--safe-\w+, )env\(safe-area/.test(text));
    expect(raw.map(([f]) => f)).toEqual([]);
  });
});
