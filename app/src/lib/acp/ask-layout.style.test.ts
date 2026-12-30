import { describe, expect, it } from 'vitest';
import { declOf } from '../../test/css';
import ask from './AcpAsk.svelte?raw';
import tab from './AcpTab.svelte?raw';

describe('a permission card on a short screen', () => {
  it('gives up the height of its details, not of the message box or the buttons', () => {
    expect(declOf(tab, '.head', 'flex-shrink')).toBe('0');
    expect(declOf(tab, '.asks', 'min-height')).toBe('0');
    expect(declOf(tab, '.asks', 'flex-shrink')).toBeUndefined();
    expect(declOf(ask, '.opts .btn', 'align-items')).toBe('flex-start');
    expect(declOf(ask, ':global(.phone) .opts .btn.long', 'flex-basis')).toBe('100%');
    expect(declOf(ask, '.info', 'overflow-y')).toBe('auto');
    expect(declOf(ask, '.info', 'flex-shrink')).toBe('1');
    expect(declOf(ask, '.info', 'min-height')).toBe('40px');
  });
});
