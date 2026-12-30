import { t } from '../i18n.svelte';
import { acpTitles, ensureAcpTitles } from './titles.svelte';
import { acpApi } from './api';

export function acpTabLabel(id: string): string {
  const hit = acpTitles.get(id);
  if (hit) return hit;
  queueMicrotask(() => ensureAcpTitles(acpApi));
  return t('tabs.acp');
}
