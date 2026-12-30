interface CopyHost {
  copyToClipboard?: (text: string) => void;
}

type ListenerHost = Pick<EventTarget, 'addEventListener' | 'removeEventListener'>;

// ghostty-web writes the selection (drag, double/triple click, Cmd+C) through navigator.clipboard with an
// execCommand fallback; the macOS webview rejects both, so the copy is lost. Route every copy through the app.
const MARKER_CHAR = String.fromCodePoint(0x10fffc);

export function routeCopies(sm: CopyHost | undefined, copy: (text: string) => Promise<void>) {
  if (!sm?.copyToClipboard) return;
  sm.copyToClipboard = (text) => {
    if (text) copy(text.includes(MARKER_CHAR) ? text.replaceAll(MARKER_CHAR, ' ').replace(/ +$/gm, '') : text).catch(() => {});
  };
}

// ghostty-web ends mouse selection on document mouseup. Native drags and focus changes can cancel
// the pointer before WebKit delivers that event, leaving its selection manager stuck in drag mode.
export function finishSelectionOnInterruption(win: ListenerHost, terminal: ListenerHost, doc: Pick<EventTarget, 'dispatchEvent'>): () => void {
  const finish = () => doc.dispatchEvent(new Event('mouseup', { bubbles: true }));
  win.addEventListener('blur', finish);
  terminal.addEventListener('pointercancel', finish);
  return () => {
    win.removeEventListener('blur', finish);
    terminal.removeEventListener('pointercancel', finish);
  };
}

interface MouseHost extends ListenerHost {
  contains(node: Node | null): boolean;
  getBoundingClientRect(): { left: number; top: number; right: number; bottom: number };
}

// ghostty-web reports a button release to the program only when the mouseup lands on the terminal.
// A press released on the tab bar, a menu or another window left a program that reads the mouse
// (Claude Code, tmux, vim) holding the button: it then selected text on every mouse move. Listens
// to pointerup: a right click whose menu takes the release gets no mouseup at all.
export function releaseOutside(win: ListenerHost, terminal: MouseHost, release: (button: number, clientX: number, clientY: number) => void): () => void {
  const held = new Map<number, [number, number]>();
  const down = (e: Event) => {
    const m = e as MouseEvent;
    held.set(m.button, [m.clientX, m.clientY]);
  };
  const up = (e: Event) => void held.delete((e as MouseEvent).button);
  const flush = (place: (pressed: [number, number]) => [number, number]) => {
    const lost = [...held];
    held.clear();
    for (const [button, pressed] of lost) release(button, ...place(pressed));
  };
  const pointerUp = (e: Event) => {
    const p = e as PointerEvent;
    if (!held.size || terminal.contains(p.target as Node | null)) return;
    const r = terminal.getBoundingClientRect();
    const at: [number, number] = [Math.max(r.left, Math.min(p.clientX, r.right - 1)), Math.max(r.top, Math.min(p.clientY, r.bottom - 1))];
    flush(() => at);
  };
  const drop = () => flush((pressed) => pressed);
  terminal.addEventListener('mousedown', down);
  terminal.addEventListener('mouseup', up);
  win.addEventListener('pointerup', pointerUp, true);
  win.addEventListener('pointercancel', drop, true);
  win.addEventListener('blur', drop);
  return () => {
    terminal.removeEventListener('mousedown', down);
    terminal.removeEventListener('mouseup', up);
    win.removeEventListener('pointerup', pointerUp, true);
    win.removeEventListener('pointercancel', drop, true);
    win.removeEventListener('blur', drop);
  };
}
