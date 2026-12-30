import { isPhone, ui } from '../mobile/ui.svelte';
import { app } from '../state.svelte';
import { newTabKey } from '../tabs/tabs';
import { openInFocused, update } from '../workspace/workspace.svelte';

export function openAcpTab(id: string) {
  const key = newTabKey('acp', id);
  app.view = 'agents';
  if (isPhone()) ui.tab = 'agents';
  update((l) => openInFocused(l, key));
  app.selectedKey = key;
}
