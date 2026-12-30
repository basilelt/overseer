import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import SystemChip from './SystemChip.svelte';
import source from './SystemChip.svelte?raw';
import title from '../TitleBar.svelte?raw';
import { declOf } from '../../../test/css';

const sample = vi.hoisted(() => ({ t: 1, platform: 'linux', supported: true, cpu: { total: 12 }, mem: { used: 4, total: 10 }, gpus: [{ util: 8, vramUsed: 3, vramTotal: 10 }] }));

vi.mock('../../state.svelte', () => ({ app: { connected: true, conn: { target: { kind: 'local' } }, client: {}, open: () => {} } }));
vi.mock('../../system/session', () => ({ systemSession: () => null }));
vi.mock('../../system/monitor.svelte', () => ({ system: { unavailable: false, current: sample, use: () => () => {} } }));

let comp: Record<string, unknown> | null = null;

afterEach(() => {
  if (comp) unmount(comp);
  comp = null;
  document.body.innerHTML = '';
});

describe('SystemChip in a narrow title bar', () => {
  it('renders the full and the short text so the width picks one', () => {
    comp = mount(SystemChip, { target: document.body });
    flushSync();
    expect(document.body.querySelector('.full')?.textContent).toMatch(/^CPU \d+%/);
    expect(document.body.querySelector('.short')?.textContent).toMatch(/^C \d+%/);
  });

  it('shortens below 1320 px of title bar content and falls back to the icon below 1200 px', () => {
    expect(declOf(source, '.short', 'display')).toBe('none');
    expect(declOf(source, '.full', 'display', '@container titlebar (max-width: 1320px)')).toBe('none');
    expect(declOf(source, '.short', 'display', '@container titlebar (max-width: 1320px)')).toBe('inline');
    expect(declOf(source, '.short', 'display', '@container titlebar (max-width: 1200px)')).toBe('none');
  });

  it('measures against the title bar', () => {
    expect(declOf(title, '.bar', 'container')).toBe('titlebar / inline-size');
  });
});
