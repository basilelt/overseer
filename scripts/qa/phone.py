import json
import os
import sys
import urllib.request
from playwright.sync_api import sync_playwright

from drive import launch, open_app, shot

MODES = ["android", "android-tablet", "android-tablet-landscape", "iphone", "ipad", "ipad-landscape"]

BANNER = """() => {
  const b = document.querySelector('.banner');
  if (!b) return ['no banner'];
  const r = b.getBoundingClientRect();
  const out = [];
  if (r.height > 52) out.push(`banner is ${Math.round(r.height)} px tall`);
  for (const e of b.querySelectorAll('button, .msg')) {
    const c = e.getBoundingClientRect();
    if (c.right > innerWidth + 1 || c.left < -1) out.push(`${e.className} sits outside the screen`);
  }
  return out;
}"""

VARIANTS = """(tall) => {
  const real = document.querySelector('.banner');
  if (!real) return ['no banner'];
  if (!document.documentElement.classList.contains('phone')) return [];
  const btn = real.querySelector('button');
  const msg = real.querySelector('.msg');
  const host = real.parentElement;
  const variants = {
    auth: ['Review'],
    error: ['Retry', 'Connect'],
    idle: ['Reconnect', 'Connect'],
    update: ['Restart', 'Later'],
    keep: ['Keep running', 'Not now'],
    hooks: ['Install', 'Not now', 'Never'],
  };
  const out = [];
  for (const [name, labels] of Object.entries(variants)) {
    const b = real.cloneNode(false);
    b.innerHTML = real.querySelector('svg')?.outerHTML ?? '';
    const m = msg.cloneNode(false);
    m.textContent = 'Keep Workstation running 24/7? It starts at boot.';
    b.append(m);
    labels.forEach((l, i) => {
      const x = btn.cloneNode(false);
      x.className = btn.className.replace(/\\b(primary|ghost)\\b/g, '').trim() + (i === 0 && labels.length > 1 ? ' primary' : '');
      x.textContent = l;
      b.append(x);
    });
    host.insertBefore(b, real);
    const r = b.getBoundingClientRect();
    if (tall && r.height > 52) out.push(`${name} banner is ${Math.round(r.height)} px tall`);
    for (const x of b.querySelectorAll('button')) {
      const c = x.getBoundingClientRect();
      if (c.right > innerWidth + 1 || c.left < -1) out.push(`${name} "${x.textContent}" sits outside the screen`);
      const cx = c.left + c.width / 2, cy = c.top + c.height / 2;
      const top = document.elementFromPoint(cx, Math.max(0, cy - 21));
      const bottom = document.elementFromPoint(cx, cy + 21);
      if (top !== x || bottom !== x) out.push(`${name} "${x.textContent}" has a hit area under 44 px`);
    }
    b.remove();
  }
  return out;
}"""

CHIP = """() => {
  const on = document.querySelector('[role=tablist] .chip.on');
  const strip = on?.parentElement;
  if (!document.documentElement.classList.contains('phone')) return [];
  if (!on) return ['no selected tab'];
  const s = strip.getBoundingClientRect();
  const c = on.getBoundingClientRect();
  return c.left < s.left - 1 || c.right > s.right + 1 ? ['selected tab is cut by the toolbar'] : [];
}"""

SCROLL = """async () => {
  const strip = document.querySelector('[role=tablist]');
  if (strip.scrollWidth <= strip.clientWidth + 2) return [];
  strip.scrollLeft = strip.scrollWidth;
  await new Promise((r) => setTimeout(r, 900));
  return strip.scrollLeft < 20 ? ['strip jumps back to the selected tab after it was scrolled'] : [];
}"""

LONG_TITLE = """() => {
  const t = document.querySelector('.titles .title');
  const h = document.querySelector('button.host');
  if (!t) return ['no header title'];
  if (!h) return ['no host chip'];
  const out = [];
  const line = parseFloat(getComputedStyle(t).lineHeight) || parseFloat(getComputedStyle(t).fontSize) * 1.3;
  const tr = t.getBoundingClientRect();
  if (tr.height > 2 * line + 2) out.push(`long title spans ${Math.round(tr.height / line)} lines`);
  if (t.scrollHeight <= t.clientHeight + 1) out.push('long title is not long enough to test the clamp');
  const c = h.getBoundingClientRect();
  if (c.width < 8 || c.right > innerWidth + 1 || c.left < -1) out.push('host chip is pushed off the header');
  if (tr.right > c.left + 1) out.push('title overlaps the host chip');
  return out;
}"""

MESSAGE = """() => {
  const m = document.querySelector('.banner .msg');
  return m && m.scrollHeight > m.clientHeight + 1 ? ['banner message is cut'] : [];
}"""

def long_title(pg):
    base = os.environ.get("QA_API", f"http://127.0.0.1:{os.environ.get('QA_PORT', '47811')}")
    lines = json.load(urllib.request.urlopen(f"{base}/v1/lines"))
    text = " ".join(["A very long session title that has to wrap"] * 4)
    for item in lines:
        req = urllib.request.Request(f"{base}/v1/lines/{item['line']['id']}/title", data=json.dumps({"title": text}).encode(), headers={"Content-Type": "application/json"}, method="PUT")
        urllib.request.urlopen(req).read()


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
                if not mode.endswith("landscape"):
                    long_title(pg)
                    pg.wait_for_timeout(800)
                    shot(pg, f"phone-long-title-{mode}-{theme}")
                    off_title = [f"long title: {o}" for o in pg.evaluate(LONG_TITLE)]
                else:
                    off_title = []
                off = off_title + pg.evaluate(BANNER) + pg.evaluate(VARIANTS, True) + pg.evaluate(CHIP) + pg.evaluate(MESSAGE)
                if not mode.endswith("landscape"):
                    pg.set_viewport_size({"width": 360, "height": 740})
                    pg.wait_for_timeout(500)
                    off += [f"360 px: {o}" for o in pg.evaluate(VARIANTS, False)]
                    off += [f"360 px: {o}" for o in pg.evaluate(CHIP) + pg.evaluate(MESSAGE)]
                    off += pg.evaluate(SCROLL)
                for o in off:
                    print(f"FAIL {mode} {theme}: {o}")
                bad += len(off)
                b.close()
            print(f"{mode}: checked every banner variant and the tab strip")
    sys.exit(1 if bad else 0)
