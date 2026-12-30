import { mount, unmount, untrack } from 'svelte';
import { app } from '../state.svelte';
import '../i18n/parts/settings.use';
import { t } from '../i18n.svelte';
import { appendDraft } from '../chat/chat-drafts';
import { chatCapable } from '../chat/viewmode';
import { isWebBuild } from '../daemon/client';
import { onPresence, presence } from '../presence';
import { settings } from '../settings/settings.svelte';
import { awaitReply, sendTo, type AgentPort } from './agent';
import { VoiceSession, type VoiceConfig } from './core';
import { keptStore } from './kept-store';
import { openMic, type MicHandlers } from './mic';
import { pickStt } from './stt';
import { pickSpeaker } from './tts';
import type { TurnState } from './turn';
import type { HeardBack } from './vad';
import { KEY_VOICE_ECHO, readJson, writeJson } from '../storage';
import { hostKey } from '../window';
import { vstate } from './voice-state.svelte';

export const port: AgentPort = {
  selectedLine: () => app.selected?.lineId ?? null,
  state: (id) => {
    const l = app.data.lines.find((x) => x.line.id === id);
    return l ? { busy: !!l.local?.busy, needsInput: !!l.local?.needsInput } : null;
  },
  broadcast: (req) => app.api.broadcast(req),
  chat: (id, q) => app.api.chat(id, q),
  onActivity: (fn) => {
    const a = app.onChange(() => fn());
    const b = app.onChat(() => fn());
    return () => {
      a();
      b();
    };
  },
};

const config = (): VoiceConfig => ({ silenceMs: settings.voiceSilenceMs ?? 900, speak: settings.voiceSpeak ?? true, lang: settings.locale, rate: 1 });

let pill: Record<string, unknown> | null = null;
let mounting = false;
let pillReady: Promise<void> = Promise.resolve();

const PAINT_MS = 120;

function painted(): Promise<void> {
  return new Promise((resolve) => {
    const raf = globalThis.requestAnimationFrame?.bind(globalThis);
    if (!raf) return resolve();
    const timer = setTimeout(resolve, PAINT_MS);
    raf(() =>
      raf(() => {
        clearTimeout(timer);
        resolve();
      }),
    );
  });
}

async function openAfterPill(h: MicHandlers) {
  await null;
  await pillReady;
  await painted();
  return openMic(h);
}

const shown = () => vstate.phase !== 'off' || !!vstate.error || vstate.kept > 0;

function syncPill() {
  const want = shown();
  if (!want && pill) {
    void unmount(pill);
    pill = null;
  } else if (want && !pill && !mounting && typeof document !== 'undefined') {
    mounting = true;
    pillReady = import('../components/voice/VoicePill.svelte')
      .then(({ default: VoicePill }) => {
        if (shown()) pill = mount(VoicePill, { target: document.body });
      })
      .catch(() => app.notify(t('settings.voice.pillFailed'), 'error', { label: t('settings.voice.retry'), run: syncPill }))
      .finally(() => (mounting = false));
  }
}

function publish(s: TurnState) {
  vstate.phase = s.phase;
  vstate.muted = s.muted;
  vstate.suspended = s.suspended;
  vstate.error = s.error;
  vstate.kept = s.kept;
  vstate.ignored = s.ignored?.text ?? '';
  if (s.phase === 'off') voice.release();
  voice.awaitClick(s.error === 'mic-blocked');
  syncPill();
}

const saved = keptStore();

const CLICKS = ['pointerup', 'keydown'];

class Voice {
  private session = new VoiceSession({
    open: openAfterPill,
    speaker: pickSpeaker(),
    stt: () => pickStt({ mode: isWebBuild() ? 'browser' : (settings.voiceStt ?? 'auto'), url: isWebBuild() ? '' : (settings.voiceSttUrl ?? ''), key: settings.voiceSttKey ?? '', model: settings.voiceSttModel ?? 'whisper-1', lang: settings.locale }),
    target: () => port.selectedLine(),
    send: (text, to, signal) => sendTo(port, text, to, signal),
    reply: (ticket, signal, more) => awaitReply(port, ticket, signal, more),
    draft: (text, to, tell) => {
      const line = app.data.lines.find((l) => l.line.id === to)?.line;
      if (!line || !chatCapable({ kind: line.agent, lineId: to })) return false;
      appendDraft(to, text);
      if (tell) app.notify(t('settings.voice.drafted'), 'info');
      return true;
    },
    host: () => hostKey(app.conn.target),
    takes: (id) => app.data.lines.some((l) => l.line.id === id && l.line.state !== 'held' && l.line.state !== 'hung-up'),
    saved,
    heardBack: {
      load: () => {
        const h = readJson(KEY_VOICE_ECHO) as Partial<HeardBack> | null;
        return typeof h?.silent === 'boolean' && typeof h.known === 'number' ? { silent: h.silent, known: h.known } : null;
      },
      save: (h) => void writeJson(KEY_VOICE_ECHO, h),
    },
    config,
    words: () => ({ code: t('settings.voice.codeOnScreen'), more: t('settings.voice.moreOnScreen') }),
    onState: publish,
    onMicWait: (w) => {
      vstate.micWait = w;
    },
  });
  private off: (() => void) | null = null;
  private watch: (() => void) | null = null;
  private click: ((e: Event) => void) | null = null;

  get on() {
    return this.session.state.phase !== 'off';
  }

  start() {
    if (this.on) return;
    this.bind();
    this.session.dispatch({ type: 'enable' });
    this.sync();
  }

  stop() {
    this.session.dispatch({ type: 'disable' });
    if (!this.session.state.kept) this.session.dispatch({ type: 'dismissError' });
    this.unbind();
  }

  toggle() {
    if (this.on) this.stop();
    else this.start();
  }

  toggleMute() {
    this.session.dispatch({ type: this.session.state.muted ? 'unmute' : 'mute' });
  }

  async restoreKept() {
    this.session.restore(await saved.load());
  }

  retry() {
    this.session.retry();
  }

  sendIgnored() {
    this.session.dispatch({ type: 'sendIgnored' });
  }

  /** The browser refuses to run audio until the page is clicked: start on that click. */
  awaitClick(blocked: boolean) {
    if (blocked === !!this.click || typeof window === 'undefined') return;
    if (this.click) {
      for (const ev of CLICKS) window.removeEventListener(ev, this.click, true);
      this.click = null;
      return;
    }
    this.click = (e) => {
      if (!(e.target instanceof Element && e.target.closest('[data-voice-pill]'))) this.start();
    };
    for (const ev of CLICKS) window.addEventListener(ev, this.click, true);
  }

  dismissError() {
    this.session.dispatch({ type: 'dismissError' });
    if (!this.on) this.unbind();
  }

  private sync() {
    const hide = !presence().visible && !settings.voiceBackground;
    this.session.dispatch({ type: hide ? 'suspend' : 'resume' });
  }

  private bind() {
    if (this.off) return;
    this.off = onPresence(() => this.sync());
    this.watch = $effect.root(() => {
      $effect(() => {
        void settings.voiceBackground;
        untrack(() => this.sync());
      });
    });
  }

  release() {
    this.unbind();
  }

  private unbind() {
    this.off?.();
    this.off = null;
    this.watch?.();
    this.watch = null;
  }
}

export const voice = new Voice();
