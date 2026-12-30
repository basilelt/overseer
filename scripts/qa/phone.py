import sys
from playwright.sync_api import sync_playwright

from drive import launch, open_app, shot

MODES = ["android", "android-tablet", "iphone", "ipad"]

BANNER = """() => {
  const b = document.querySelector('.banner');
  if (!b) return ['no banner'];
  const r = b.getBoundingClientRect();
  const out = [];
  if (r.height > 52) out.push(`banner is ${Math.round(r.height)} px tall`);
  for (const e of b.querySelectorAll('button, .msg')) {
    const c = e.getBoundingClientRect();
    if (c.right > innerWidth + 1 || c.left < -1) out.push(`${e.className} sits outside the screen`);
    if (e.tagName === 'BUTTON' && c.height < 36) out.push(`button "${e.textContent.trim()}" is ${Math.round(c.height)} px tall`);
  }
  return out;
}"""

CHIP = """() => {
  const on = document.querySelector('[role=tablist] .chip.on');
  const strip = on?.parentElement;
  if (!on) return ['no selected tab'];
  const s = strip.getBoundingClientRect();
  const c = on.getBoundingClientRect();
  return c.left < s.left - 1 || c.right > s.right + 1 ? ['selected tab is cut by the toolbar'] : [];
}"""

if __name__ == "__main__":
    modes = sys.argv[1:] or MODES
    bad = 0
    with sync_playwright() as p:
        for mode in modes:
            for theme in ("light", "dark"):
                b, pg, errors = launch(p, mode=mode)
                open_app(pg, f"?theme={theme}&qaos=android")
                pg.locator("text=Add server >> visible=true").first.click()
                pg.wait_for_timeout(500)
                pg.locator("input >> visible=true").nth(0).fill("Workstation")
                pg.locator("input >> visible=true").nth(1).fill("qa")
                pg.locator("text=Save and connect >> visible=true").first.click()
                pg.wait_for_timeout(4000)
                skip = pg.locator("text=Skip >> visible=true")
                if skip.count():
                    skip.first.click()
                    pg.wait_for_timeout(400)
                later = pg.locator("text=Not now >> visible=true")
                if later.count() > 1:
                    later.last.click()
                    pg.wait_for_timeout(500)
                shot(pg, f"phone-{mode}-{theme}")
                off = pg.evaluate(BANNER) + pg.evaluate(CHIP)
                for o in off:
                    print(f"FAIL {mode} {theme}: {o}")
                bad += len(off)
                b.close()
            print(f"{mode}: checked the keep-running banner and the tab strip")
    sys.exit(1 if bad else 0)
