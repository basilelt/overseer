import { afterEach, describe, expect, it } from 'vitest';
import { ft } from './strings';
import { loadLocale, setLocale, t } from '../i18n.svelte';
import { dialogsEn } from '../i18n/parts/dialogs';

afterEach(() => {
  setLocale('en');
});

describe('ft', () => {
  it('reads the lazy feedback strings in English without registering them by hand', () => {
    expect(ft('offline')).toBe(dialogsEn['feedback.offline']);
    expect(t('feedback.sendWith')).toBe(dialogsEn['feedback.sendWith']);
  });

  it('fills the params', () => {
    expect(ft('send', { agent: 'Codex' })).toBe(dialogsEn['feedback.send'].replace('{agent}', 'Codex'));
  });

  it('keeps the startup feedback strings readable too', () => {
    expect(ft('title')).toBe('Send feedback');
  });

  it('prefers a loaded locale', async () => {
    await loadLocale('fr');
    setLocale('fr');
    expect(ft('title')).not.toBe('Send feedback');
  });
});
