import type { Api } from '../daemon/api';
import { app } from '../state.svelte';

export const acpApi = (): Api | null => (app.client ? app.api : null);
