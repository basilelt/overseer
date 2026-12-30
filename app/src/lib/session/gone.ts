import { DaemonError } from '../daemon/client';

export const lineGone = (e: unknown): boolean => e instanceof DaemonError && e.status === 404 && e.message.includes('no line matches');
