import { keyboardInset, layoutFor, mobileUserAgent, phoneParam, type Layout, type MobileTab } from './layout';
import { isTauri, userAgent } from '../platform';

export const ui = $state<{ layout: Layout; mobileOs: boolean; desktopApp: boolean; forcePhone: boolean; drawer: boolean; tab: MobileTab; panel: boolean }>({
  layout: 'desktop',
  mobileOs: false,
  desktopApp: false,
  forcePhone: false,
  drawer: false,
  tab: 'agents',
  panel: false,
});

export function isPhone(): boolean {
  return ui.layout === 'phone';
}

export function isPhoneOr(mobile: boolean): boolean {
  return mobile || isPhone();
}

function measure() {
  const width = globalThis.innerWidth ?? 0;
  ui.layout = layoutFor({ width, forcePhone: ui.forcePhone, mobileOs: ui.mobileOs, desktopApp: ui.desktopApp });
  globalThis.document?.documentElement.classList.toggle('phone', ui.layout === 'phone');
}

function trackKeyboard(): () => void {
  const vv = globalThis.visualViewport;
  const root = globalThis.document?.documentElement;
  if (!vv || !root) return () => {};
  let frame = 0;
  let last = -1;
  let native = false;
  const apply = () => {
    frame = 0;
    if (native) return;
    const kb = document.activeElement?.matches('input,textarea') ? keyboardInset(globalThis.innerHeight, vv.height, vv.scale || 1) : 0;
    if (kb === last) return;
    last = kb;
    root.style.setProperty('--kb', `${kb}px`);
    root.classList.toggle('kb', kb > 0);
    if (kb > 0 && vv.offsetTop > 0) globalThis.scrollTo?.(0, 0);
  };
  const schedule = () => {
    if (!frame) frame = requestAnimationFrame(apply);
  };
  const pin = () => {
    if ((native || last > 0) && vv.offsetTop > 0) globalThis.scrollTo?.(0, 0);
  };
  const shell = (e: Event) => {
    const open = !!(e as CustomEvent<{ open?: boolean }>).detail?.open;
    native = true;
    root.style.setProperty('--kb', '0px');
    root.classList.toggle('kb', open);
    if (open) globalThis.scrollTo?.(0, 0);
  };
  apply();
  addEventListener('overseer:keyboard', shell);
  try {
    const boot = (globalThis as { OverseerInsets?: { get(): string } }).OverseerInsets;
    if (boot && JSON.parse(boot.get()).open === true) shell({ detail: { open: true } } as unknown as Event);
  } catch {}
  vv.addEventListener('resize', schedule);
  vv.addEventListener('scroll', pin);
  addEventListener('resize', schedule);
  const stopResume = onResume(schedule);
  return () => {
    vv.removeEventListener('resize', schedule);
    vv.removeEventListener('scroll', pin);
    removeEventListener('resize', schedule);
    removeEventListener('overseer:keyboard', shell);
    stopResume();
    if (frame) cancelAnimationFrame(frame);
    root.style.removeProperty('--kb');
    root.classList.remove('kb');
  };
}

const SAFE = ['top', 'right', 'bottom', 'left'] as const;
type Safe = Record<(typeof SAFE)[number], number>;

function trackInsets(): () => void {
  const root = globalThis.document?.documentElement;
  const shell = (globalThis as { OverseerInsets?: { get(): string } }).OverseerInsets;
  if (!root || !shell) return () => {};
  const apply = (v: Partial<Safe>) => {
    for (const k of SAFE) root.style.setProperty(`--safe-${k}`, `${Number(v[k]) || 0}px`);
  };
  root.classList.add('native-insets');
  try {
    apply(JSON.parse(shell.get()));
  } catch {}
  const on = (e: Event) => apply((e as CustomEvent<Partial<Safe>>).detail ?? {});
  addEventListener('overseer:insets', on);
  return () => {
    removeEventListener('overseer:insets', on);
    root.classList.remove('native-insets');
    for (const k of SAFE) root.style.removeProperty(`--safe-${k}`);
  };
}

export function startLayout(mobileOs = false): () => void {
  ui.forcePhone = typeof location !== 'undefined' && phoneParam(location.search);
  ui.mobileOs = mobileOs || mobileUserAgent(userAgent());
  ui.desktopApp = !ui.mobileOs && isTauri();
  measure();
  addEventListener('resize', measure);
  const stopResume = onResume(measure);
  const stopKeyboard = trackKeyboard();
  const stopInsets = trackInsets();
  return () => {
    removeEventListener('resize', measure);
    stopResume();
    stopKeyboard();
    stopInsets();
  };
}

export function onResume(fn: () => void): () => void {
  if (typeof document === 'undefined') return () => {};
  const visible = () => {
    if (document.visibilityState === 'visible') fn();
  };
  document.addEventListener('visibilitychange', visible);
  addEventListener('online', fn);
  return () => {
    document.removeEventListener('visibilitychange', visible);
    removeEventListener('online', fn);
  };
}
