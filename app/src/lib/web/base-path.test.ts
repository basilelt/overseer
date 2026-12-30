import { describe, expect, it } from 'vitest';

const sources = import.meta.glob('../../**/*.svelte', { query: '?raw', import: 'default', eager: true }) as Record<string, string>;

describe('base path', () => {
  it('has no component that loads an asset from the site root, which 404s under /overseer/app/', () => {
    const bad = Object.entries(sources).flatMap(([file, src]) => [...src.matchAll(/\b(?:src|href)=["'`]\/(?!\/)[^"'`]*\.(?:svg|png|jpg|webp|wasm|json|css|js)["'`]/g)].map((m) => `${file}: ${m[0]}`));
    expect(bad).toEqual([]);
  });

  it('has sources to look at', () => {
    expect(Object.keys(sources).length).toBeGreaterThan(50);
  });
});
