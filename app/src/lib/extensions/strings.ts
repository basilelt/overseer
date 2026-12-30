import '../i18n/parts/ext.use';
import { type Sub, t } from '../i18n.svelte';

type Key = Sub<'ext'>;

export function xt(key: Key, params?: Record<string, string | number>): string {
  return t(`ext.${key}`, params);
}
