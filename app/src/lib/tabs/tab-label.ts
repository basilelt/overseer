import { gt } from '../github/strings';
import { t } from '../i18n.svelte';
import { reviewTitle } from '../review/open';
import { app, projectName } from '../state.svelte';
import { st } from '../system/strings';
import type { TabInfo } from './tabs';
import { ust } from '../usage/strings';
import { acpTitles } from '../acp/titles.svelte';

export function tabLabel(tab: TabInfo): string {
  if (tab.item) return tab.item.title;
  if (tab.kind === 'browser') {
    try {
      return tab.arg ? new URL(tab.arg).host || tab.arg : t('tabs.browser');
    } catch {
      return tab.arg || t('tabs.browser');
    }
  }
  if (tab.kind === 'review') return t('tabs.review', { title: reviewTitle(tab.key) ?? tab.arg });
  if (tab.kind === 'graph') return t('tabs.graphOf', { name: projectName(app.projects, tab.arg) });
  if (tab.kind === 'worktrees') return t('tabs.worktreesOf', { name: projectName(app.projects, tab.arg) });
  if (tab.kind === 'system') return st('title');
  if (tab.kind === 'usage') return ust('title');
  if (tab.kind === 'prs') return gt('title');
  if (tab.kind === 'acp') return acpTitles.get(tab.arg) ?? (void import('../acp/titles-load').then((m) => m.loadAcpTitles()), t('tabs.acp'));
  return tab.key;
}
