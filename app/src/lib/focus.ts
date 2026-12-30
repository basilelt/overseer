export function captureFocus(doc: Pick<Document, 'activeElement' | 'body'> | undefined = typeof document === 'undefined' ? undefined : document): () => void {
  const el = doc?.activeElement;
  return () => {
    if (el && el instanceof HTMLElement && el !== doc!.body && el.isConnected) el.focus();
  };
}

interface Opener {
  el: HTMLElement;
  task?: string;
  dialog: Element | null;
}
const openers = new WeakMap<Element, Opener | null>();

function back(from: Opener | null | undefined): HTMLElement | null {
  if (!from) return null;
  if (from.el.isConnected) return from.el;
  const card = from.task && document.querySelector<HTMLElement>(`[data-task="${CSS.escape(from.task)}"]`);
  return card || back(from.dialog && openers.get(from.dialog));
}

/**
 * Call it while the dialog's component is created, before one of its fields takes the focus, then with the dialog
 * once it is there. What that returns gives the focus back: to what had it, or, when that was in a dialog this one
 * replaced, to what had it before that one.
 */
export function dialogFocus(): (dialog: HTMLElement) => () => void {
  const el = typeof document === 'undefined' ? null : document.activeElement;
  const from = el && el instanceof HTMLElement && el !== document.body ? { el, task: el.closest<HTMLElement>('[data-task]')?.dataset.task, dialog: el.closest('[role="dialog"]') } : null;
  return (dialog) => {
    openers.set(dialog, from);
    return () => {
      const active = document.activeElement;
      if (!active || active === document.body || dialog.contains(active)) back(from)?.focus({ preventScroll: true });
    };
  };
}

/** WebKit sends neither change nor blur for a field that is removed while it has the focus, which loses the edit. */
export function commitField() {
  const el = document.activeElement;
  if (el instanceof HTMLElement && el.matches('input,textarea,select') && el.closest('[role="dialog"]')) el.blur();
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
