import sys
from playwright.sync_api import sync_playwright

from drive import MODES, launch, open_app, shot

CHECK = """() => {
  const scrolls = (e) => { for (let p = e.parentElement; p; p = p.parentElement) if (/auto|scroll/.test(getComputedStyle(p).overflowX)) return true; return false; };
  return [...document.querySelectorAll('button, input, select, a')]
  .filter((e) => e.checkVisibility() && !scrolls(e))
  .map((e) => [e, e.getBoundingClientRect()])
  .filter(([, r]) => r.width && (r.right > innerWidth + 1 || r.left < -1))
  .map(([e, r]) => `${e.tagName.toLowerCase()} "${(e.textContent || e.getAttribute('aria-label') || '').trim().slice(0, 30)}" at ${Math.round(r.left)}..${Math.round(r.right)} of ${innerWidth}`);
}"""

SPILL = """() => [...document.querySelectorAll('*')]
  .filter((e) => {
    const cs = getComputedStyle(e);
    if (!/flex/.test(cs.display) || cs.overflowX !== 'visible' || !e.checkVisibility()) return false;
    const r = e.getBoundingClientRect();
    return r.width && [...e.children].some((c) => {
      if (/absolute|fixed/.test(getComputedStyle(c).position)) return false;
      const b = c.getBoundingClientRect();
      return b.width && (b.right > r.right + 1 || b.left < r.left - 1);
    });
  })
  .map((e) => `children spill out of ${e.tagName.toLowerCase()}.${String(e.className).split(' ')[0]} (${Math.round(e.getBoundingClientRect().width)} px wide)`)"""

SMALL = """() => [...document.querySelectorAll('button, a, input, select, [role=tab], [role=switch]')]
  .filter((e) => e.checkVisibility() && getComputedStyle(e).pointerEvents !== 'none' && !(e.tagName === 'A' && getComputedStyle(e).display === 'inline'))
  .map((e) => [e, (e.closest('label') || e).getBoundingClientRect()])
  .filter(([, r]) => r.width && (r.width < 24 || r.height < 24))
  .map(([e, r]) => `${e.tagName.toLowerCase()}.${String(e.className).replace(/svelte-\w+/g, '').trim().split(' ')[0]} "${(e.getAttribute('aria-label') || e.textContent || '').trim().slice(0, 24)}" is ${Math.round(r.width)}x${Math.round(r.height)}, under 24x24`)"""

CHIP = """() => {
  const on = document.querySelector('[role=tablist] .chip.on');
  const strip = on?.parentElement;
  if (!strip || !on) return [];
  const s = strip.getBoundingClientRect();
  const c = on.getBoundingClientRect();
  return c.left < s.left - 1 || c.right > s.right + 1 ? [`selected tab is cut by the toolbar: ${Math.round(c.left)}..${Math.round(c.right)} in strip ${Math.round(s.left)}..${Math.round(s.right)}`] : [];
}"""

BANDS = """() => [...document.querySelectorAll('.diff .body')].flatMap((b) => {
  const w = [...b.querySelectorAll('.ln')].map((l) => Math.round(l.getBoundingClientRect().width));
  return w.length && new Set(w).size > 1 ? [`diff rows have different widths (${[...new Set(w)].join(', ')}): their bands stop short of the scroll width`] : [];
})"""

BANNER = """() => {
  const b = document.querySelector('.banner');
  return b && b.getBoundingClientRect().height > 52 ? [`banner is ${Math.round(b.getBoundingClientRect().height)} px tall`] : [];
}"""

TITLE = """() => {
  const t = document.querySelector('.mshell .top .titles');
  const h = document.querySelector('.mshell .top .host');
  if (!t || !h) return [];
  return t.getBoundingClientRect().right > h.getBoundingClientRect().left + 1 ? ['header title runs under the host chip'] : [];
}"""

VIEWS = {"agents": "Agents", "tasks": "Tasks"}
DESKTOP_LAYOUT = {"web", "android-tablet-landscape", "ipad-landscape"}

if __name__ == "__main__":
    modes = sys.argv[1:] or list(MODES)
    bad = 0
    with sync_playwright() as p:
        for mode in modes:
            b, pg, errors = launch(p, mode=mode)
            open_app(pg, "?theme=light")
            row = pg.locator("text=main >> visible=true")
            if row.count():
                row.first.click()
                pg.wait_for_timeout(800)
            for view, label in VIEWS.items():
                tab = pg.locator(f"text={label} >> visible=true")
                if tab.count():
                    tab.first.click()
                    pg.wait_for_timeout(800)
                off = pg.evaluate(CHECK) + sorted(set(pg.evaluate(SPILL))) + pg.evaluate(CHIP) + pg.evaluate(TITLE) + pg.evaluate(BANNER) + pg.evaluate(BANDS)
                if mode in DESKTOP_LAYOUT:
                    off += sorted(set(pg.evaluate(SMALL)))
                shot(pg, f"overflow-{mode}-{view}")
                for o in off:
                    print(f"FAIL {mode} {view}: {o}")
                bad += len(off)
            if mode in DESKTOP_LAYOUT:
                pg.keyboard.press("Control+,")
                pg.wait_for_timeout(800)
                off = sorted(set(pg.evaluate(SMALL)))
                for o in off:
                    print(f"FAIL {mode} settings: {o}")
                bad += len(off)
                pg.keyboard.press("Escape")
            for e in errors:
                print(f"FAIL {mode}: {e}")
            bad += len(errors)
            b.close()
            print(f"{mode}: checked {', '.join(VIEWS)}")
    sys.exit(1 if bad else 0)
