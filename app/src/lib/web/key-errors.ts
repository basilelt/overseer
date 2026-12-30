import { KeyImportError, type KeyImportReason } from './ssh/keys';

export function keyImportReason(e: unknown): KeyImportReason | null {
  return e instanceof KeyImportError ? e.reason : null;
}
