import { describe, expect, it } from 'vitest';
import { declOf } from '../../test/css';
import { en } from '../i18n/en';
import appCss from '../../app.css?raw';
import spaceBlock from '../components/sidebar/SpaceBlock.svelte?raw';
import sessionRow from '../components/sidebar/SessionRow.svelte?raw';
import spacesView from '../components/sidebar/SpacesView.svelte?raw';
import tabBar from '../components/workspace/TabBar.svelte?raw';
import sessionWeb from '../components/browser/SessionWeb.svelte?raw';
import browserView from '../components/browser/BrowserView.svelte?raw';
import modeToggle from '../components/chat/ModeToggle.svelte?raw';
import sourceControl from '../git/SourceControl.svelte?raw';
import diffView from '../components/panel/DiffView.svelte?raw';
import chips from '../components/mobile/MobileChips.svelte?raw';
import shell from '../components/mobile/MobileShell.svelte?raw';
import banner from '../components/ui/ConnBanner.svelte?raw';
import settings from '../components/overlays/SettingsDialog.svelte?raw';
import serverSettings from '../components/overlays/ServerSettings.svelte?raw';
import updateSettings from '../components/overlays/UpdateSettings.svelte?raw';
import notificationSettings from '../components/overlays/NotificationSettings.svelte?raw';
import editedFiles from '../components/panel/EditedFiles.svelte?raw';
import planLimits from '../components/panel/PlanLimits.svelte?raw';
import sessionCost from '../components/panel/SessionCost.svelte?raw';
import sidePanel from '../components/panel/SidePanel.svelte?raw';
import workLog from '../components/panel/WorkLog.svelte?raw';
import systemChip from '../components/system/SystemChip.svelte?raw';
import titleBar from '../components/TitleBar.svelte?raw';

const px = (v: string | undefined) => parseFloat(v ?? '0');

describe('desktop controls reach a 24px hit target', () => {
  const sized: [string, string, string, string][] = [
    ['sidebar collapse chevron', '.chev', 'width', spaceBlock],
    ['sticky note button', '.note', 'width', sessionRow],
    ['sticky note button', '.note', 'height', sessionRow],
    ['other sessions chip', '.chip', 'height', spacesView],
    ['new group button', '.add', 'width', spacesView],
    ['new group button', '.add', 'height', spacesView],
    ['tab close', '.x', 'width', tabBar],
    ['tab close', '.x', 'height', tabBar],
    ['page close', '.x', 'width', sessionWeb],
    ['page close', '.x', 'height', sessionWeb],
    ['chat/terminal toggle', 'button', 'min-height', modeToggle],
    ['source control icon button', '.icon-btn.sm', 'width', sourceControl],
    ['source control icon button', '.icon-btn.sm', 'height', sourceControl],
    ['source control file name', '.fname', 'min-height', sourceControl],
    ['source control small button', '.btn.sm', 'height', sourceControl],
    ['session web address bar', 'form input', 'min-height', sessionWeb],
    ['browser address bar', 'form input', 'min-height', browserView],
    ['switch', 'input.switch', 'height', appCss],
  ];
  it.each(sized)('%s: %s %s is at least 24px', (_n, sel, prop, src) => {
    expect(px(declOf(src, sel, prop))).toBeGreaterThanOrEqual(24);
  });

  it('keeps the switch knob inside its track', () => {
    const h = px(declOf(appCss, 'input.switch', 'height'));
    expect(px(declOf(appCss, 'input.switch::after', 'height'))).toBeLessThanOrEqual(h - 4);
  });
});

describe('helper text is at least the readable size', () => {
  const rules: [string, string, string][] = [
    ['settings hint', settings, '.hint'],
    ['settings helper', settings, 'small'],
    ['server settings helper', serverSettings, 'small'],
    ['update settings helper', updateSettings, 'small'],
    ['notification settings hint', notificationSettings, '.hint'],
    ['notification settings helper', notificationSettings, 'small'],
    ['edited files directory', editedFiles, '.dir'],
    ['plan limits row', planLimits, '.row'],
    ['session cost split', sessionCost, '.split'],
    ['session cost note', sessionCost, '.small'],
    ['side panel profile', sidePanel, '.profile'],
    ['side panel meta', sidePanel, '.meta'],
    ['work log time', workLog, '.at'],
  ];
  it.each(rules)('%s is not 11px', (_n, src, sel) => {
    expect(declOf(src, sel, 'font-size')).toBe('var(--fs-sm)');
  });

  it('keeps the mode toggle on the scale', () => {
    expect(declOf(modeToggle, 'button', 'font')).toBe('var(--fs-sm) var(--font)');
  });
});

describe('side panel diff rows', () => {
  it('share one column as wide as the longest row, so every band spans the scroll width', () => {
    expect(declOf(diffView, '.body', 'display')).toBe('grid');
    expect(declOf(diffView, '.body', 'grid-template-columns')).toBe('minmax(max-content, 1fr)');
    expect(declOf(diffView, '.body', 'overflow-x')).toBe('auto');
  });
});

describe('phone tab strip', () => {
  it('fades the edge that hides more tabs and leaves room after the last chip', () => {
    expect(declOf(chips, '.strip.more-end', 'mask-image')).toContain('transparent');
    expect(declOf(chips, '.strip.more-start', 'mask-image')).toContain('transparent');
    expect(declOf(chips, '.strip', 'padding-inline-end')).toBe('4px');
    expect(declOf(chips, '.strip', 'scroll-padding-inline')).toBe('16px');
    expect(declOf(chips, '.chip', 'max-width')).toBe('min(220px, calc(100% - 56px))');
  });

  it('keeps the selected chip in view when the strip scrolls', () => {
    expect(chips).toContain("inline: 'center'");
    expect(chips).toContain('onscroll={measure}');
    expect(chips).toContain('untrack(() => reveal(key))');
    expect(chips).toContain('untrack(measure)');
  });
});

describe('phone header title', () => {
  it('wraps to two lines instead of one ellipsis beside the host chip', () => {
    expect(declOf(shell, '.title', '-webkit-line-clamp')).toBe('2');
    expect(declOf(shell, '.title', 'line-clamp')).toBe('2');
    expect(declOf(shell, '.title', 'white-space')).toBeUndefined();
  });

  it('caps the host chip so it leaves the title most of the row', () => {
    expect(px(declOf(shell, '.host', 'max-width'))).toBeLessThanOrEqual(34);
  });
});

describe('keep-running banner', () => {
  it('fits two lines of message and compact buttons on a phone', () => {
    expect(declOf(banner, '.msg.wrap', 'line-clamp')).toBe('2');
    expect(px(declOf(banner, ':global(:root.phone) .btn', 'min-height'))).toBe(28);
    expect(px(declOf(banner, ':global(:root.phone) .banner', 'padding'))).toBe(8);
  });

  it('gives each phone banner button a 44px hit area with a vertical tap box', () => {
    const visual = px(declOf(banner, ':global(:root.phone) .btn', 'min-height'));
    const inset = (declOf(banner, ':global(:root.phone) .btn::after', 'inset') ?? '').split(' ');
    expect(visual + 2 + 2 * (-px(inset[0]) - 1)).toBeGreaterThanOrEqual(44);
    expect(inset[1]).toBe('0');
    expect(declOf(banner, ':global(:root.phone) .btn', 'position')).toBe('relative');
  });

  it('still says what it offers and for which host', () => {
    expect(en['lifecycle.offer']).toContain('{host}');
    expect(en['lifecycle.offer']).toContain('24/7');
    expect(declOf(banner, ':global(:root.phone) .msg.wrap', 'line-clamp')).toBe('none');
    expect(en['lifecycle.keep']).toBe('Keep running');
  });
});

describe('title bar icon buttons keep their size when the bar is crowded', () => {
  it('does not let the flex row shrink them under 24px', () => {
    expect(declOf(titleBar, '.bar :global(.icon-btn)', 'flex')).toBe('none');
    expect(px(declOf(appCss, '.icon-btn', 'width'))).toBeGreaterThanOrEqual(24);
  });

  it('keeps the system chip whole and swaps its text for a shorter one as the bar narrows', () => {
    expect(declOf(systemChip, '.chip', 'flex')).toBe('none');
    expect(declOf(systemChip, '.short', 'display', '@container titlebar (max-width: 1320px)')).toBe('inline');
    expect(declOf(systemChip, '.short', 'display', '@container titlebar (max-width: 1200px)')).toBe('none');
  });
});
