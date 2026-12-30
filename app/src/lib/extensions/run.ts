import { app } from '../state.svelte';
import { extensionsApi } from './api';
import { xt } from './strings';

export async function runExtCommand(ext: string, command: string, title: string): Promise<void> {
  await extensionsApi(app.requireClient()).runCommand(ext, command);
  app.notify(xt('commandDone', { title }));
}
