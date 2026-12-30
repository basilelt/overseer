import '../i18n/parts/dialogs.use';
import { type Sub, t } from '../i18n.svelte';

type FKey = Sub<'feedback'>;

export function ft(key: FKey, params?: Record<string, string | number>): string {
  return t(`feedback.${key}`, params);
}
