import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import VoicePill from './VoicePill.svelte';
import { vstate } from '../../voice/voice-state.svelte';
import { voice } from '../../voice/voice.svelte';

let comp: Record<string, unknown> | null = null;
const icon = (label: string) => document.body.querySelector(`[aria-label="${label}"] svg`)?.getAttribute('class') ?? '';

function show(state: Partial<typeof vstate>) {
  Object.assign(vstate, { phase: 'listening', muted: false, suspended: false, error: null, micWait: false }, state);
  comp = mount(VoicePill, { target: document.body });
  flushSync();
}

afterEach(() => {
  if (comp) unmount(comp);
  comp = null;
  document.body.innerHTML = '';
  vi.restoreAllMocks();
});

describe('VoicePill icons', () => {
  it('dismisses an error with a cross, not a check mark, and stops with a square', () => {
    show({ error: 'stt-offline' });
    expect(icon('Dismiss')).toContain('lucide-x');
    expect(icon('Dismiss')).not.toContain('check');
    expect(icon('Stop voice')).toContain('lucide-square');
  });

  it('runs dismiss and stop from their own buttons', () => {
    const dismiss = vi.spyOn(voice, 'dismissError').mockImplementation(() => {});
    const stop = vi.spyOn(voice, 'stop').mockImplementation(() => {});
    show({ error: 'stt-offline' });
    (document.body.querySelector('[aria-label="Dismiss"]') as HTMLElement).click();
    (document.body.querySelector('[aria-label="Stop voice"]') as HTMLElement).click();
    expect(dismiss).toHaveBeenCalledOnce();
    expect(stop).toHaveBeenCalledOnce();
  });
});
