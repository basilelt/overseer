import { describe, expect, it } from 'vitest';
import { render } from 'svelte/server';
import ExtNode from './ExtNode.svelte';
import type { UiNode } from '../../extensions/types';

const html = (node: UiNode, inputs: Record<string, string> = {}, net = true) => render(ExtNode, { props: { node, inputs, act: () => {}, busy: false, net } }).body;

describe('ExtNode', () => {
  it('escapes the text an extension sends, never rendering it as HTML', () => {
    const out = html({ type: 'stack', children: [{ type: 'text', text: '<img src=x onerror=alert(1)>' }, { type: 'heading', text: '<b>x</b>' }, { type: 'code', text: '</pre><script>1</script>' }] });
    expect(out).not.toMatch(/<(img|b|script)[\s>\/]/i);
    expect(out).toContain('&lt;img');
  });

  it('draws a table, a list, a badge and a progress bar', () => {
    const out = html({ type: 'stack', children: [{ type: 'table', columns: ['A'], rows: [['1']] }, { type: 'list', items: ['x'] }, { type: 'badge', text: 'ok' }, { type: 'progress', value: 0.5, label: 'half' }] });
    expect(out).toMatch(/<th[^>]*>A<\/th>/);
    expect(out).toMatch(/<td[^>]*>1<\/td>/);
    expect(out).toContain('<li>x</li>');
    expect(out).toContain('ok');
    expect(out).toContain('value="0.5"');
  });

  it('draws a button and an input with their labels', () => {
    const out = html({ type: 'row', children: [{ type: 'input', name: 'n', placeholder: 'Add a note' }, { type: 'button', label: 'Add', action: 'add' }] }, { n: '' });
    expect(out).toContain('placeholder="Add a note"');
    expect(out).toContain('>Add</button>');
  });

  it('draws a safe link and no link for an unsafe address', () => {
    expect(html({ type: 'link', label: 'go', url: 'https://example.com' })).toContain('href="https://example.com/"');
    expect(html({ type: 'link', label: 'go', url: 'javascript:alert(1)' })).not.toContain('href');
  });

  it('draws nothing for an unknown element type', () => {
    expect(html({ type: 'iframe', src: 'https://x' })).not.toContain('iframe');
  });
});
