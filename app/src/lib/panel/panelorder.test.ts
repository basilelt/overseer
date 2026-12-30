import { describe, expect, it } from 'vitest';
import { moveSection, normalizeOrder } from './panelorder';

describe('side panel order', () => {
  it('fills missing sections and drops unknown or duplicate ones', () => {
    expect(normalizeOrder(undefined)).toEqual(['last', 'log', 'todos', 'delegations', 'files', 'diff', 'cost']);
    expect(normalizeOrder(['diff', 'nope', 'diff', 'log'])).toEqual(['diff', 'log', 'last', 'todos', 'delegations', 'files', 'cost']);
  });

  it('moves a section before or after another', () => {
    expect(moveSection(undefined, 'diff', 'last', false)).toEqual(['diff', 'last', 'log', 'todos', 'delegations', 'files', 'cost']);
    expect(moveSection(undefined, 'last', 'files', true)).toEqual(['log', 'todos', 'delegations', 'files', 'last', 'diff', 'cost']);
    expect(moveSection(undefined, 'log', 'log', true)).toEqual(['last', 'log', 'todos', 'delegations', 'files', 'diff', 'cost']);
  });
});
