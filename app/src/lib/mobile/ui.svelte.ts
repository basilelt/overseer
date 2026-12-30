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

let nativeKb = false;

function trackKeyboard(): () => void {
  const vv = globalThis.visualViewport;
  const root = globalThis.document?.documentElement;
  if (!vv || !root) return () => {};
  let frame = 0;
  let last = -1;
  const apply = () => {
    frame = 0;
    if (nativeKb) return;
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
    if ((nativeKb || last > 0) && vv.offsetTop > 0) globalThis.scrollTo?.(0, 0);
  };
  apply();
  vv.addEventListener('resize', schedule);
  vv.addEventListener('scroll', pin);
  addEventListener('resize', schedule);
  const stopResume = onResume(schedule);
  return () => {
    vv.removeEventListener('resize', schedule);
    vv.removeEventListener('scroll', pin);
    removeEventListener('resize', schedule);
    stopResume();
    if (frame) cancelAnimationFrame(frame);
    root.style.removeProperty('--kb');
    root.classList.remove('kb');
  };
}

const SAFE = ['top', 'right', 'bottom', 'left'];

function trackInsets(): () => void {
  const shell = (globalThis as { OverseerInsets?: { get(): string } }).OverseerInsets;
  if (!shell) return () => {};
  const root = document.documentElement;
  const apply = (v: Record<string, number | boolean>) => {
    for (const k of SAFE) root.style.setProperty(`--safe-${k}`, `${v[k] ?? 0}px`);
    nativeKb = true;
    root.classList.toggle('kb', !!v.open);
  };
  try {
    apply(JSON.parse(shell.get()));
  } catch {}
  const on = (e: Event) => apply((e as CustomEvent).detail);
  addEventListener('overseer:insets', on);
  return () => {
    removeEventListener('overseer:insets', on);
    nativeKb = false;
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
