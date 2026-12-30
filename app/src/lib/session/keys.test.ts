import { describe, expect, it } from 'vitest';
import { groupIdOf, groupKey, isGroupKey, isLineKey, isTermKey, lineIdOf, lineKey, termIdOf, termKey } from './keys';

describe('session keys', () => {
  it('keeps the persisted formats', () => {
    expect([lineKey('a1'), termKey('t-2'), groupKey('g3')]).toEqual(['line:a1', 'term:t-2', 'group:g3']);
  });

  it('reads the id back, colons included', () => {
    expect(lineIdOf(lineKey('a:b'))).toBe('a:b');
    expect(termIdOf(termKey('t'))).toBe('t');
    expect(groupIdOf(groupKey('g'))).toBe('g');
  });

  it('tells the kinds apart', () => {
    const keys = ['line:1', 'term:1', 'group:1', 'review:line:1', '', null, undefined];
    expect(keys.filter(isLineKey)).toEqual(['line:1']);
    expect(keys.filter(isTermKey)).toEqual(['term:1']);
    expect(keys.filter(isGroupKey)).toEqual(['group:1']);
  });
});
