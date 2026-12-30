import { describe, expect, it } from 'vitest';
import { declOf } from '../../../test/css';
import shell from './MobileShell.svelte?raw';
import chips from './MobileChips.svelte?raw';

const SHORT = '@media (max-height: 500px) and (orientation: landscape)';
const WIDE_SHORT = '@media (max-height: 500px) and (min-width: 560px)';

describe('CSS guard: phone shell in a short landscape viewport', () => {
  it('puts the nav labels beside the icons so the bar takes 40 px instead of 56', () => {
    expect(declOf(shell, '.bottom button', 'flex-direction', SHORT)).toBe('row');
    expect(declOf(shell, '.bottom button', 'min-height', SHORT)).toBe('40px');
  });

  it('drops the workspace subtitle there to give the chat the height', () => {
    expect(declOf(shell, '.subtitle', 'display', SHORT)).toBe('none');
  });

  it('hides the title bar there while the keyboard is open so the composer stays on screen', () => {
    expect(declOf(shell, ':global(:root.kb) .top', 'display', WIDE_SHORT)).toBe('none');
    expect(declOf(shell, ':global(:root.kb) .mshell', 'padding-top', WIDE_SHORT)).toBe('var(--safe-top)');
  });

  it('hides the session chips there while the keyboard is open', () => {
    expect(declOf(chips, ':global(:root.kb) .chips', 'display', WIDE_SHORT)).toBe('none');
  });

  it('keeps the portrait nav at 56 px', () => {
    expect(declOf(shell, '.bottom button', 'min-height')).toBe('56px');
  });
});
