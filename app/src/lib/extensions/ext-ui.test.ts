import { describe, expect, it } from 'vitest';
import { clean, inputsOf, panelKey, parsePanelKey, progressOf, safeUrl, str } from './ext-ui';
import type { UiNode } from './types';

describe('safeUrl', () => {
  it('accepts http and https only', () => {
    expect(safeUrl('https://example.com/a')).toBe('https://example.com/a');
    expect(safeUrl('HTTP://example.com')).toBe('http://example.com/');
    for (const bad of ['javascript:alert(1)', 'data:text/html,x', 'file:///etc/passwd', '//evil.com', 'https://', 'http://a b/', '', null, 3]) expect(safeUrl(bad)).toBeNull();
  });
});

describe('clean', () => {
  it('keeps known elements and drops unknown ones with their subtree', () => {
    const tree = { type: 'stack', children: [{ type: 'text', text: 'a' }, { type: 'iframe', src: 'x' }, { type: 'row', children: [{ type: 'script' }, { type: 'badge', text: 'b' }] }] };
    expect(clean(tree)).toEqual({ type: 'stack', children: [{ type: 'text', text: 'a' }, { type: 'row', children: [{ type: 'badge', text: 'b' }] }] });
  });

  it('drops a link that is not http(s)', () => {
    expect(clean({ type: 'link', url: 'javascript:x' })).toBeNull();
    expect(clean({ type: 'link', url: 'https://a.b' })).toEqual({ type: 'link', url: 'https://a.b' });
  });

  it('refuses non-objects and a tree nested too deeply', () => {
    expect(clean(null)).toBeNull();
    expect(clean('x')).toBeNull();
    let deep: UiNode = { type: 'text' };
    for (let i = 0; i < 20; i++) deep = { type: 'stack', children: [deep] };
    const out = clean(deep);
    let depth = 0;
    for (let n = out; n?.children?.length; n = n.children[0]) depth++;
    expect(depth).toBeLessThanOrEqual(12);
  });

  it('stops after too many elements', () => {
    const wide = { type: 'stack', children: Array.from({ length: 5000 }, () => ({ type: 'text', text: 'x' })) };
    expect(clean(wide)?.children?.length ?? 0).toBeLessThan(2100);
  });
});

describe('inputsOf', () => {
  it('collects every named input with its initial value', () => {
    const tree: UiNode = { type: 'stack', children: [{ type: 'input', name: 'a', value: 'x' }, { type: 'row', children: [{ type: 'input', name: 'b' }, { type: 'input' }] }] };
    expect(inputsOf(tree)).toEqual({ a: 'x', b: '' });
    expect(inputsOf(null)).toEqual({});
  });
});

describe('small helpers', () => {
  it('turns values into display text', () => {
    expect([str('a'), str(3), str(null), str(undefined)]).toEqual(['a', '3', '', '']);
  });

  it('keeps a progress fraction between 0 and 1', () => {
    expect([progressOf(0.4), progressOf(7), progressOf(-1), progressOf('x'), progressOf('0.5')]).toEqual([0.4, 1, 0, 0, 0.5]);
  });

  it('round-trips a panel key and refuses malformed ones', () => {
    expect(parsePanelKey(panelKey('hello', 'main'))).toEqual({ ext: 'hello', panel: 'main' });
    for (const bad of [null, '', 'hello', 'a/b/c', '/b', 'a/']) expect(parsePanelKey(bad)).toBeNull();
  });
});
