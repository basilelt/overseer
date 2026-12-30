import { acpEn } from './parts/acp';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { core } from './parts/core';
import { en } from './en';
import { settingsEn } from './parts/settings';
import { tourEn } from './parts/tour';
import { extEn } from './parts/ext';
import { proofEn } from './parts/proof';
import { websshEn } from './parts/webssh';
import { localnetEn } from './parts/localnet';
import { delegationEn } from './parts/delegation';
import { reviewEn } from './parts/review';
import { mobileEn } from './parts/mobile';
import { dialogsEn } from './parts/dialogs';

type Part = { ns: string[]; keep?: string[]; dict: Record<string, string>; use: string };

const LAZY: Record<string, Part> = {
  settings: { ns: ['settings.'], dict: settingsEn, use: 'settings.use' },
  tour: { ns: ['tour.'], dict: tourEn, use: 'tour.use' },
  ext: { ns: ['ext.'], dict: extEn, use: 'ext.use' },
  webssh: { ns: ['webssh.'], dict: websshEn, use: 'webssh.use' },
  localnet: { ns: ['localnet.'], dict: localnetEn, use: 'localnet.use' },
  delegation: { ns: ['delegation.'], dict: delegationEn, use: 'delegation.use' },
  proof: { ns: ['proofs.'], dict: proofEn, use: 'proof.use' },
  acp: { ns: ['acp.'], dict: acpEn, use: 'acp.use' },
  review: { ns: ['review.', 'git.', 'map.', 'panel.', 'live.'], keep: ['review.failed', 'review.thread', 'review.thread_deleted', 'review.unresolved', 'git.changed', 'git.button'], dict: reviewEn, use: 'review.use' },
  mobile: { ns: ['mobile.', 'connect.', 'demo.', 'apk.'], keep: ['mobile.term.'], dict: mobileEn, use: 'mobile.use' },
  dialogs: {
    ns: ['keys.', 'uninstall.', 'record.', 'cost.', 'hooks.', 'lifecycle.', 'auth.', 'taskType.', 'file.', 'skills.', 'pane.', 'dictation.', 'browser.', 'tab.', 'wsstate.', 'card.', 'model.', 'feedback.'],
    keep: ['feedback.title', 'feedback.commented', 'feedback.created', 'feedback.view'],
    dict: dialogsEn,
    use: 'dialogs.use',
  },
};

const esc = (s: string) => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
const kept = (key: string, keep: string[] = []) => keep.some((k) => (k.endsWith('.') ? key.startsWith(k) : key === k));
const readsLazyKey = ({ ns, dict }: Part, src: string) => {
  const keys = new RegExp(`['"\`]((?:${ns.map(esc).join('|')})[A-Za-z$][^'"\`]*)`, 'g');
  return [...src.matchAll(keys)].some(([, k]) => k in dict || k.includes('${'));
};

afterEach(() => {
  vi.resetModules();
});

describe('split English dictionary', () => {
  it('keeps every key once across the startup and lazy parts', () => {
    const parts = [core, ...Object.values(LAZY).map((p) => p.dict)];
    const total = parts.reduce((n, p) => n + Object.keys(p).length, 0);
    expect(Object.keys(en).length).toBe(total);
  });

  it('keeps each lazy namespace out of the startup dictionary', () => {
    for (const { ns, keep, dict } of Object.values(LAZY)) {
      expect(Object.keys(dict).filter((k) => !ns.some((n) => k.startsWith(n)) || kept(k, keep))).toEqual([]);
      expect(Object.keys(core).filter((k) => ns.some((n) => k.startsWith(n)) && !kept(k, keep))).toEqual([]);
    }
  });
});

describe('registering a lazy namespace', () => {
  it('answers with the raw key until the namespace is registered, then with English', async () => {
    const { t, setLocale } = await import('../i18n.svelte');
    setLocale('en');
    expect(t('tour.palette')).toBe('tour.palette');
    expect(t('common.cancel')).toBe('Cancel');
    await import('./parts/tour.use');
    expect(t('tour.palette')).toBe(tourEn['tour.palette']);
    expect(t('settings.theme')).toBe('settings.theme');
    await import('./parts/settings.use');
    expect(t('settings.theme')).toBe(settingsEn['settings.theme']);
    expect(t('tour.palette')).toBe(tourEn['tour.palette']);
  });

  it('is idempotent', async () => {
    const { t, registerEn } = await import('../i18n.svelte');
    registerEn(tourEn);
    registerEn(tourEn);
    expect(t('tour.palette')).toBe(tourEn['tour.palette']);
  });

  it('keeps a loaded locale ahead of the registered English', async () => {
    const { t, registerEn, setLocale, loadLocale } = await import('../i18n.svelte');
    await loadLocale('fr');
    setLocale('fr');
    registerEn(tourEn);
    expect(t('tour.palette')).not.toBe(tourEn['tour.palette']);
  });
});

describe('lazy key detection', () => {
  it('flags literal and templated lazy keys but not startup keys or event names', () => {
    const read = (src: string) => readsLazyKey(LAZY.review, src) || readsLazyKey(LAZY.mobile, src);
    expect(read(`t('${Object.keys(reviewEn)[0]}')`)).toBe(true);
    expect(read('t(`git.${k}`)')).toBe(true);
    expect(read(`t('${Object.keys(mobileEn)[0]}')`)).toBe(true);
    expect(read("emit('review.delivery')")).toBe(false);
    expect(read("t('review.failed')")).toBe(false);
    expect(read("t('review.thread_deleted')")).toBe(false);
    expect(read("t('mobile.term.copy')")).toBe(false);
    expect(read("t('reviewer.x')")).toBe(false);
  });
});

describe('every reader of a lazy namespace registers it', () => {
  const files = Object.entries(
    import.meta.glob<string>(['../**/*.ts', '../**/*.svelte', '!../**/*.test.ts', '!../i18n/**'], { query: '?raw', import: 'default', eager: true }),
  );

  it.each(Object.entries(LAZY))('%s', (name, part) => {
    const { use } = part;
    const registering = new RegExp(`i18n/parts/${use.replace('.', '\\.')}'`);
    const readers = files.filter(([, src]) => readsLazyKey(part, src) || (name === 'tour' && src.includes("tour/strings'")));
    expect(readers.length).toBeGreaterThan(0);
    const bare = readers.filter(([f, src]) => !registering.test(src) && !(name === 'tour' && src.includes("tour/strings'")) && !f.endsWith('/tour/strings.ts'));
    expect(bare.map(([f]) => f)).toEqual([]);
  });
});
