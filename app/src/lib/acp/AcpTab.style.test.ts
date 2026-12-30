import { describe, expect, it } from 'vitest';
import { declOf } from '../../test/css';
import chat from '../components/chat/ChatView.svelte?raw';
import acp from './AcpTab.svelte?raw';

describe('CSS guard: conversation list', () => {
  it('scrolls up and down only, a fraction of a pixel must not add a sideways bar', () => {
    for (const src of [acp, chat]) expect(declOf(src, '.list', 'overflow')).toBe('hidden auto');
  });
});
