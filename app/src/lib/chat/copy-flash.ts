import { errorText } from '../error-text';
import { app } from '../state.svelte';
import { COPIED_FLASH_MS } from '../timing';

export async function copyFlash(text: string, flash: (copied: boolean) => void) {
  try {
    await app.client?.copyText(text);
    flash(true);
    setTimeout(() => flash(false), COPIED_FLASH_MS);
  } catch (e) {
    app.notify(errorText(e), 'error');
  }
}
