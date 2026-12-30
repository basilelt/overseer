import { describe, expect, it } from 'vitest';
import { declOf } from '../../../test/css';
import src from './PromptCard.svelte?raw';

describe('PromptCard styling', () => {
  it('uses the attention colour like the chat header, and carries no shadow in the flow', () => {
    expect(declOf(src, '.dot', 'background')).toBe('var(--state-attention)');
    expect(declOf(src, '.card', 'border')).toContain('var(--state-attention)');
    expect(declOf(src, '.card', 'box-shadow')).toBeUndefined();
  });
});
