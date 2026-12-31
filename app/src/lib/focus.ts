export function captureFocus(doc: Pick<Document, 'activeElement' | 'body'> | undefined = typeof document === 'undefined' ? undefined : document): () => void {
  const el = doc?.activeElement;
  return () => {
    if (el && el instanceof HTMLElement && el !== doc!.body && el.isConnected) el.focus();
  };
}

interface Opener {
  el: HTMLElement | null;
  task?: string;
  dialog: HTMLElement | null;
}
const openers = new WeakMap<Element, Opener>();
const TEXT = 'input,textarea,[contenteditable="true"]';

function back(from: Opener | undefined): HTMLElement | null {
  if (!from) return null;
  if (from.el?.isConnected) return from.el;
  if (from.dialog?.isConnected) return from.dialog;
  const card = from.task && document.querySelector<HTMLElement>(`[data-task="${CSS.escape(from.task)}"]`);
  return card || (from.dialog && back(openers.get(from.dialog)));
}

function opener(): Opener {
  if (typeof document === 'undefined') return { el: null, dialog: null };
  const at = document.activeElement;
  if (at && at instanceof HTMLElement && at !== document.body) return { el: at, task: at.closest<HTMLElement>('[data-task]')?.dataset.task, dialog: at.closest<HTMLElement>('[role="dialog"]') };
  return { el: null, dialog: [...document.querySelectorAll<HTMLElement>('[aria-modal="true"]')].at(-1) ?? null };
}

/**
 * Call it while the dialog's component is created, before one of its fields takes the focus, then with the dialog
 * once it is there. What that returns gives the focus back: to what had it, or, when that was in a dialog this one
 * replaced, to what had it before that one. On a touch screen a dialog that took the focus by itself does not give
 * it back to a text field, which would raise the keyboard.
 */
export function dialogFocus(): (dialog: HTMLElement) => () => void {
  const from = opener();
  return (dialog) => {
    openers.set(dialog, from);
    const took = dialog.contains(document.activeElement);
    return () => {
      const active = document.activeElement;
      if (active && active !== document.body && !dialog.contains(active)) return;
      const to = back(from);
      if (!took || !to?.matches(TEXT) || !coarsePointer()) to?.focus({ preventScroll: true });
    };
  };
}

export const coarsePointer = () => typeof matchMedia === 'function' && matchMedia('(pointer: coarse)').matches;

/** WebKit sends neither change nor blur for a field that is removed while it has the focus, which loses the edit. */
export function commitField() {
  const el = typeof document === 'undefined' ? null : document.activeElement;
  if (el && el instanceof HTMLElement && el.matches('input,textarea,select') && el.closest('[role="dialog"]')) el.blur();
}

export async function keepFocus<T>(el: HTMLElement | undefined, run: () => Promise<T>, settle: () => Promise<void>): Promise<T> {
  const had = !!el && el.ownerDocument.activeElement === el;
  try {
    return await run();
  } finally {
    if (had && el!.isConnected) {
      await settle();
      el!.focus();
    }
  }
}

/** WebKit reports the key that ends a composition as 229 without `isComposing`. */
export const composing = (e: { isComposing?: boolean; keyCode?: number }): boolean => !!e.isComposing || e.keyCode === 229;
