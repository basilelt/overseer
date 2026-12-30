import { isPhone, ui } from '../mobile/ui.svelte';
import { app } from '../state.svelte';
import { newTabKey } from '../tabs/tabs';
import { openInFocused, update } from '../workspace/workspace.svelte';

/** Opens the task or session behind a delegated row of the run strip; false when the id is not one of those. */
export function openDelegated(id: string): boolean {
  const at = id.indexOf(':');
  const [kind, arg] = [id.slice(0, at), id.slice(at + 1)];
  if (kind === 'task') app.open('taskDetail', arg);
  else if (kind === 'acp') openAcpTab(arg);
  else return false;
  return true;
}

export function openAcpTab(id: string) {
  const key = newTabKey('acp', id);
  app.view = 'agents';
  if (isPhone()) ui.tab = 'agents';
  update((l) => openInFocused(l, key));
  app.selectedKey = key;
}
