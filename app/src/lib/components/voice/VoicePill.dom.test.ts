import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import VoicePill from './VoicePill.svelte';
import { vstate } from '../../voice/voice-state.svelte';
import { voice } from '../../voice/voice.svelte';

const phone = vi.hoisted(() => ({ on: false }));
vi.mock('../../mobile/phone.svelte', async (orig) => ({ ...(await orig<object>()), phoneOrMobile: () => phone.on }));

let comp: Record<string, unknown> | null = null;
const icon = (label: string) => document.body.querySelector(`[aria-label="${label}"] svg`)?.getAttribute('class') ?? '';

function show(state: Partial<typeof vstate>) {
  Object.assign(vstate, { phase: 'listening', muted: false, suspended: false, error: null, micWait: false, kept: 0, ignored: '' }, state);
  comp = mount(VoicePill, { target: document.body });
  flushSync();
}

afterEach(() => {
  if (comp) unmount(comp);
  comp = null;
  phone.on = false;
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

  it('gives a long message its own row above the buttons on a phone only', () => {
    const pill = () => document.body.querySelector('[data-voice-pill]')!;
    show({ error: 'stt-offline', kept: 1 });
    expect(pill().classList).not.toContain('stacked');
    unmount(comp!);
    phone.on = true;
    show({ error: 'stt-offline', kept: 1 });
    expect(pill().classList).toContain('stacked');
    unmount(comp!);
    show({ ignored: 'open a pull request' });
    expect(pill().classList).toContain('stacked');
    unmount(comp!);
    show({});
    expect(pill().classList).not.toContain('stacked');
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

  it('retries the kept words and sends the ignored ones from their buttons', () => {
    const retry = vi.spyOn(voice, 'retry').mockImplementation(() => {});
    const send = vi.spyOn(voice, 'sendIgnored').mockImplementation(() => {});
    const press = (label: string) => [...document.body.querySelectorAll('button')].find((b) => b.textContent === label)!.click();
    show({ error: 'stt-offline', kept: 1 });
    press('Retry');
    expect(retry).toHaveBeenCalledOnce();
    Object.assign(vstate, { error: null, kept: 0, ignored: 'Postgres' });
    flushSync();
    press('Send');
    expect(send).toHaveBeenCalledOnce();
  });
});
