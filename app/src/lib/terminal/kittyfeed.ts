import { isPhone } from '../mobile/ui.svelte';
import { settings } from '../settings/settings.svelte';
import { blankMarkers } from './kittycells';
import { DESKTOP_LIMITS, KittyGraphics, PHONE_LIMITS } from './kitty';
import { bindImages, clearOverlay, installKittyImages } from './kittypaint';
import { loadGhostty } from './terminal';

export interface FeedTerm {
  cols: number;
  renderer?: { metrics: { width: number; height: number } };
  wasmTerm?: { getCursor(): { x: number } };
  write(data: string | Uint8Array): void;
  selectionManager?: { copyToClipboard?: (text: string) => void };
  getSelection?(): string;
}

export interface FeedHost {
  reply(data: string): unknown;
  slot?(): (data?: string) => void;
  replaying(): boolean;
  more?(): boolean | undefined;
  changed?(): void;
}

export interface KittyTap {
  reset(): void;
  /** Writes what a replay cut short still held back. */
  flush(): void;
  off(): void;
  dispose(): void;
}

export async function attachKitty(tm: FeedTerm, h: FeedHost): Promise<KittyTap> {
  const { mod, scheduler } = await loadGhostty();
  installKittyImages(mod);
  const changed = h.changed ?? (() => scheduler.invalidate(tm as never));
  const orig = tm.write.bind(tm);
  const sm = tm.selectionManager;
  const copy = sm?.copyToClipboard;
  if (sm && copy) sm.copyToClipboard = (text) => copy(blankMarkers(text));
  const select = tm.getSelection;
  if (select) tm.getSelection = () => blankMarkers(select.call(tm));
  let gfx: KittyGraphics | null = null;
  tm.write = (data) => {
    if (typeof data === 'string') {
      gfx?.release();
      return orig(data);
    }
    if (!settings.kittyGraphics) {
      if (gfx) {
        const shown = gfx.images.size > 0;
        gfx.clear();
        if (shown) changed();
      }
      return orig(data);
    }
    if (!gfx) {
      gfx = new KittyGraphics({ cell: () => tm.renderer?.metrics ?? null, cols: () => tm.cols, cursorX: () => tm.wasmTerm?.getCursor().x ?? 0, write: orig, reply: h.reply, slot: h.slot, replaying: h.replaying, more: h.more, changed }, isPhone() ? PHONE_LIMITS : DESKTOP_LIMITS);
      bindImages(tm.renderer, gfx, () => tm.wasmTerm);
    }
    gfx.feed(data, orig);
  };
  const off = () => {
    const shown = gfx?.hasPlacements();
    gfx?.reset();
    gfx = null;
    bindImages(tm.renderer, null);
    clearOverlay(tm.renderer);
    if (shown) changed();
  };
  return {
    reset: () => gfx?.reset(),
    flush: () => gfx?.release(),
    off() {
      gfx?.release();
      off();
    },
    dispose() {
      off();
      tm.write = orig;
      if (sm && copy) sm.copyToClipboard = copy;
      if (select) tm.getSelection = select;
    },
  };
}
