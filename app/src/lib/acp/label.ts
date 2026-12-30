import { t } from '../i18n.svelte';
import { acpTitles, ensureAcpTitles } from './acp.svelte';
import { acpApi } from './api';

export function acpTabLabel(id: string): string {
  const hit = acpTitles.get(id);
  if (hit) return hit;
  queueMicrotask(() => ensureAcpTitles(acpApi));
  return t('acp.tab');
}
