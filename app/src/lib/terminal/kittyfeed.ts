import { settings } from '../settings/settings.svelte';
import { DESKTOP_LIMITS, KittyGraphics, PHONE_LIMITS } from './kitty';
import { bindImages, installKittyImages } from './kittypaint';

export interface FeedTerm {
  cols: number;
  renderer?: { metrics: { width: number; height: number } };
  wasmTerm?: { getCursor(): { x: number } };
  write(data: string | Uint8Array): void;
}

export interface FeedHost {
  reply(data: string): unknown;
  replaying(): boolean;
  changed(): void;
  phone: boolean;
}

export interface KittyTap {
  reset(): void;
  dispose(): void;
}

export async function attachKitty(tm: FeedTerm, h: FeedHost): Promise<KittyTap> {
  installKittyImages(await import('ghostty-web'));
  const orig = tm.write.bind(tm);
  let gfx: KittyGraphics | null = null;
  tm.write = (data) => {
    if (typeof data === 'string') return orig(data);
    if (!settings.kittyGraphics) {
      if (gfx) {
        const shown = gfx.images.size > 0;
        gfx.clear();
        if (shown) h.changed();
      }
      return orig(data);
    }
    if (!gfx) {
      gfx = new KittyGraphics({ cell: () => tm.renderer?.metrics ?? null, cols: () => tm.cols, cursorX: () => tm.wasmTerm?.getCursor().x ?? 0, write: orig, reply: h.reply, replaying: h.replaying, changed: h.changed }, h.phone ? PHONE_LIMITS : DESKTOP_LIMITS);
      bindImages(tm.renderer, gfx);
    }
    gfx.feed(data, orig);
  };
  return {
    reset: () => gfx?.reset(),
    dispose() {
      gfx?.reset();
      gfx = null;
      tm.write = orig;
    },
  };
}
