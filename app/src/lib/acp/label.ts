import { t } from '../i18n.svelte';
import { acpTitles } from './titles.svelte';

export const acpTabLabel = (id: string): string => {
  const hit = acpTitles.get(id);
  if (!hit) queueMicrotask(() => void import('./titles-load').then((m) => m.loadAcpTitles()));
  return hit ?? t('tabs.acp');
};
