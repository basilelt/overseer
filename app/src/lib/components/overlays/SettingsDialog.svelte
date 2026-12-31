<script lang="ts">
  import '../../i18n/parts/dialogs.use';
  import '../../i18n/parts/review.use';
  import '../../i18n/parts/settings.use';
  import { lidAvailable } from '../../lifecycle/lid.svelte';
  import { untrack } from 'svelte';
  import X from '@lucide/svelte/icons/x';
  import Search from '@lucide/svelte/icons/search';
  import ChevronLeft from '@lucide/svelte/icons/chevron-left';
  import ChevronRight from '@lucide/svelte/icons/chevron-right';
  import { isMac } from '../../platform';
  import { isWebBuild } from '../../daemon/client';
  import Modal from '../ui/Modal.svelte';
  import AgentPicker from '../ui/AgentPicker.svelte';
  import ModelField from '../ui/ModelField.svelte';
  import UpdateSettings from './UpdateSettings.svelte';
  import ServerSettings from './ServerSettings.svelte';
  import NotificationSettings from './NotificationSettings.svelte';
  import { adaptChoice, findAgent, hasModel, taskAgents } from '../../agents';
  import { allState, setAll } from '../../auto-approve';
  import { localeName, locales, t, type Key } from '../../i18n.svelte';
  import { pullAutoConcurrency, pushAutoConcurrency } from '../../settings/auto-concurrency';
  import { saveSettings, settings } from '../../settings/settings.svelte';
  import { setAgentForward } from '../../host/agent-forward';
  import { COLOR_TOKENS, type ColorToken, type Mode, type PresetColors, type ThemePref } from '../../theme/theme';
  import { contrastWarnings, fullColors, presetsFor, readableOn } from '../../theme/theme-edit';
  import { createPreset, deletePreset, editPreset, selectPreset } from '../../theme/theme-edit.svelte';
  import { app } from '../../state.svelte';
  import { diag, dt } from '../../diag/diag.svelte';
  import { feedback } from '../../feedback/feedback.svelte';
  import { ft } from '../../feedback/strings';
  import { DEFAULT_REPO, PRIVACY_URL } from '../../feedback/feedback';
  import { openExternal } from '../../ports/ports.svelte';
  import { organizer } from '../../workspace/organize.svelte';
  import { BUNDLED_FONT, clampLineHeight, FONT_SUGGESTIONS } from '../../theme/fonts';
  import type { AgentInfo, Effort, HookAgentStatus } from '../../types';
  import type { StatuslineStatus } from '../../usage/types';
  import { hookable, hostId } from '../../hooks';
  import { hooks, loadHooks, setHooks } from '../../hooks.svelte';
  import { installTargets, SKILLS, startInstall, type SkillId } from '../../skills';
  import { loadSwitchboard, switchboard } from '../../switchboard.svelte';
  import { canImport } from '../../switchboard';
  import { tt } from '../../tour/strings';
  import { replayTour } from '../../tour/replay';
  import { clampScrollback, MAX_SCROLLBACK_LINES, MIN_SCROLLBACK_LINES } from '../../terminal/scroll';
  import { browsers } from '../../browsers.svelte';
  import { updater } from '../../updater.svelte';
  import { apk } from '../../mobile/apk-update.svelte';
  import { en } from '../../i18n/en';
  import { availableCategories, availableSections, categoryCounts, escapeAction, initialCategory, isHit, phonePage, pickCategory, search, SECTIONS, showEntry, showSection, type CategoryId, type Gates, type SectionId } from '../../settings/settings-index';
  import { phoneOrMobile } from '../../mobile/phone.svelte';
  import { clampFinite, commitNumber } from '../../clamp';
  import { FONT_SIZE_MAX, FONT_SIZE_MIN } from '../../terminal/terminal-font';
  import { errorText } from '../../error-text';

  let { onclose }: { onclose: () => void } = $props();
  const apkSettings = __SELF_UPDATE__ ? () => import('../mobile/ApkUpdateSettings.svelte') : null;

  const themes: ThemePref[] = ['auto', 'light', 'dark'];
  const themeKey: Record<ThemePref, Key> = { auto: 'settings.theme.system', light: 'settings.theme.light', dark: 'settings.theme.dark' };
  const modes: Mode[] = ['light', 'dark'];
  const presetOf = (m: Mode) => (m === 'dark' ? settings.darkPreset : settings.lightPreset);
  const customOf = (m: Mode) => settings.customPresets.find((p) => p.id === presetOf(m) && p.mode === m);
  let draft = $state<{ id: string; name: string; colors: PresetColors } | null>(null);
  const warnings = $derived(draft ? contrastWarnings(draft.colors) : []);
  let dirty = false;
  let colorTimer: ReturnType<typeof setTimeout> | undefined;
  const flushDraft = () => {
    clearTimeout(colorTimer);
    if (dirty && draft) editPreset(draft.id, { name: draft.name.trim() || undefined, colors: $state.snapshot(draft.colors) });
    dirty = false;
  };
  // WebKit's native picker can fire `input` on every drag step; saving recreates terminals, so preview live and save once settled.
  function forgetHost(host?: string) {
    const { [host ?? '']: _, ...agentForward } = settings.agentForward ?? {};
    saveSettings({ recentHosts: settings.recentHosts.filter((x) => x.host !== host), agentForward });
  }

  function touchDraft() {
    dirty = true;
    clearTimeout(colorTimer);
    colorTimer = setTimeout(flushDraft, 300);
  }
  function openEditor(id: string) {
    flushDraft();
    const p = settings.customPresets.find((x) => x.id === id);
    draft = p ? { id, name: p.name, colors: fullColors($state.snapshot(p)) } : null;
  }
  function closeEditor() {
    flushDraft();
    draft = null;
  }
  function choosePreset(m: Mode, id: string) {
    closeEditor();
    selectPreset(m, id);
  }
  function newPreset(m: Mode) {
    closeEditor();
    openEditor(createPreset(m, t('settings.palette.custom')));
  }
  function removePreset(id: string) {
    dirty = false;
    clearTimeout(colorTimer);
    draft = null;
    deletePreset(id);
  }
  function pickColor(k: ColorToken, v: string) {
    if (!draft) return;
    draft.colors[k] = v;
    touchDraft();
  }
  $effect(() => flushDraft);
  const agents = $derived(taskAgents(app.agents));
  const info = $derived(findAgent(app.agents, settings.defaultAgent));
  const efforts = $derived<Effort[]>(info?.efforts ?? ['low', 'medium', 'high', 'max']);
  let autoApprove = $state<Record<string, boolean>>({});
  let autoApproveLoaded = $state(false);
  let autoApproveBusy = $state<string | null>(null);
  const autoApproveAgents = $derived(app.agents.filter((agent) => Object.hasOwn(autoApprove, agent.id)));
  const autoApproveAll = $derived(allState(autoApprove, autoApproveAgents.map((agent) => agent.id)));

  function setAgent(id: string) {
    const next = adaptChoice(findAgent(app.agents, id), { model: settings.defaultModel, effort: settings.defaultEffort });
    saveSettings({ defaultAgent: id, defaultModel: next.model, ...(next.effort ? { defaultEffort: next.effort } : {}) });
  }

  function setFeedbackAgent(id: string) {
    saveSettings({ feedbackAgent: id === settings.defaultAgent ? undefined : id });
  }

  const hookRows = $derived(hookable(hooks.status));
  let skillAgent = $state<Partial<Record<SkillId, string>>>({});
  let skillBusy = $state(false);
  async function installSkill(skill: SkillId, agent: AgentInfo) {
    if (skillBusy) return;
    skillBusy = true;
    try {
      const here = app.here();
      const term = await startInstall(app.api.createTerm, skill, agent, t('skills.done'));
      if (here()) app.followSession(term);
      onclose();
    } catch (e) {
      app.notify(errorText(e), 'error');
    } finally {
      skillBusy = false;
    }
  }
  function hookDetail(h: HookAgentStatus): string {
    const state = h.installed && !h.current ? t('hooks.outdated') : !h.configured && !h.installed ? t('hooks.unavailable') : '';
    return [t(`hooks.mech.${h.mechanism}`), state, h.note].filter(Boolean).join(' · ');
  }
  const openHost = $derived(app.connected && app.conn.phase === 'connected' ? hostId(app.conn) : null);
  $effect(() => {
    void openHost;
    untrack(() => {
      loadHooks(true);
      loadSwitchboard(true);
    });
  });

  let statusline = $state<StatuslineStatus | null>(null);
  let statuslineBusy = $state(false);
  let sttFound = $state<string | null | false>(null);
  async function detectVoiceStt() {
    const { detectStt } = await import('../../voice/detect');
    const url = await detectStt();
    if (url) saveSettings({ voiceSttUrl: url, voiceStt: 'auto' });
    sttFound = url ?? false;
  }
  $effect(() => {
    if (!app.connected || app.conn.phase !== 'connected') return;
    untrack(() => {
      const here = app.here();
      statusline = null;
      app.api
        .statusline()
        .catch(() => null)
        .then((s) => here() && (statusline = s));
    });
  });
  async function setStatusline(on: boolean) {
    statuslineBusy = true;
    try {
      const here = app.here();
      const next = await app.api.setStatusline(on);
      if (!here()) return;
      statusline = next;
      if (statusline.changed && statusline.backup) app.notify(t('settings.statuslineBackup', { path: statusline.backup }), 'info');
    } catch (e) {
      app.notify(errorText(e), 'error');
    } finally {
      statuslineBusy = false;
    }
  }

  $effect(() => {
    if (!app.connected || app.conn.phase !== 'connected') return;
    untrack(() => {
      const here = app.here();
      app.api
        .autoOrganize()
        .then((r) => here() && saveSettings({ autoOrganize: r.enabled }))
        .catch(() => {});
      app.api
        .agentTasks()
        .then((r) => here() && saveSettings({ agentTasks: r.enabled }))
        .catch(() => {});
      app.api
        .proofImagesInPr()
        .then((r) => here() && saveSettings({ proofImagesInPr: r.value }))
        .catch(() => {});
      pullAutoConcurrency(app.api, here).catch(() => {});
    });
  });
  async function setAutoConcurrency(el: HTMLInputElement, v: number) {
    const here = app.here();
    try {
      await pushAutoConcurrency(app.api, v, here);
    } catch (e) {
      if (here()) el.value = String(settings.autoConcurrency);
      app.notify(errorText(e), 'error');
    }
  }
  async function setOnHost(key: 'autoOrganize' | 'agentTasks' | 'proofImagesInPr', on: boolean, ask: () => Promise<boolean>) {
    const here = app.here();
    saveSettings({ [key]: on });
    try {
      const now = await ask();
      if (here()) saveSettings({ [key]: now });
    } catch (e) {
      if (here()) saveSettings({ [key]: !on });
      app.notify(errorText(e), 'error');
    }
  }
  const setProofImages = (on: boolean) => setOnHost('proofImagesInPr', on, async () => (await app.api.setProofImagesInPr(on)).value);
  const setAgentTasks = (on: boolean) => setOnHost('agentTasks', on, async () => (await app.api.setAgentTasks(on)).enabled);
  const setAutoOrganize = (on: boolean) => setOnHost('autoOrganize', on, async () => (await app.api.setAutoOrganize(on)).enabled);

  $effect(() => {
    if (!app.connected || app.conn.phase !== 'connected') {
      autoApprove = {};
      autoApproveLoaded = false;
      return;
    }
    autoApprove = {};
    autoApproveLoaded = false;
    untrack(() => {
      const here = app.here();
      app.api
        .agentSettings()
        .then((r) => {
          if (!here()) return;
          autoApprove = r.autoApprove;
          autoApproveLoaded = true;
        })
        .catch((e) => {
          if (!here()) return;
          autoApprove = {};
          autoApproveLoaded = false;
          app.notify(errorText(e), 'error');
        });
    });
  });
  async function setAgentAutoApprove(agent: string, el: HTMLInputElement) {
    if (!autoApproveLoaded || autoApproveBusy) return;
    const previous = autoApprove[agent] ?? true;
    const here = app.here();
    autoApprove[agent] = el.checked;
    autoApproveBusy = agent;
    try {
      const r = await app.api.setAgentAutoApprove(agent, el.checked);
      if (here()) autoApprove = r.autoApprove;
    } catch (e) {
      if (here()) {
        autoApprove[agent] = previous;
        el.checked = previous;
      }
      app.notify(errorText(e), 'error');
    } finally {
      autoApproveBusy = null;
    }
  }

  async function setAllAutoApprove(el: HTMLInputElement) {
    if (!autoApproveLoaded || autoApproveBusy) return;
    autoApproveBusy = '*';
    const here = app.here();
    try {
      const next = await setAll(app.api, autoApprove, autoApproveAgents.map((agent) => agent.id), el.checked);
      if (here()) autoApprove = next;
    } catch (e) {
      if (here()) autoApprove = (e as { autoApprove?: Record<string, boolean> }).autoApprove ?? autoApprove;
      app.notify(errorText(e), 'error');
    } finally {
      autoApproveBusy = null;
      el.checked = autoApproveAll === 'on';
      el.indeterminate = autoApproveAll === 'mixed';
    }
  }

  const phoneLinks = $derived(phoneOrMobile());
  const linkValue = $derived(settings.linkTarget === 'browser' && !phoneLinks ? `browser:${settings.linkBrowser}` : settings.linkTarget === 'browser' ? 'default' : settings.linkTarget);
  $effect(() => void browsers.load(!phoneLinks));
  function setLink(v: string) {
    if (v.startsWith('browser:')) saveSettings({ linkTarget: 'browser', linkBrowser: v.slice(8) });
    else saveSettings({ linkTarget: v === 'default' ? 'default' : 'overseer' });
  }

  const phone = $derived(phoneOrMobile());
  const gates = $derived<Gates>({
    desktop: !phone,
    nonMac: !isMac,
    connected: app.connected,
    localServer: lidAvailable(),
    profiles: !!app.profiles,
    hooks: !!hooks.status,
    updater: updater.enabled && !app.mobile,
    apk: __SELF_UPDATE__ && apk.enabled && apk.updates,
    switchboard: canImport(switchboard.status),
  });
  const text = (k: Key) => [t(k), en[k]];
  let query = $state('');
  let cat = $state<CategoryId | null>(untrack(() => (phoneOrMobile() ? (app.overlayArg === 'notifications' ? 'notifications' : null) : initialCategory(app.overlayArg))));
  let searchEl: HTMLInputElement | undefined;
  const result = $derived(query.trim() ? search(query, gates, text) : null);
  const categories = $derived(availableCategories(gates));
  const current = $derived(phone ? (categories.some((c) => c.id === cat) ? cat : null) : pickCategory(cat, gates));
  const page = $derived(phone ? phonePage(query, current) : 'section');
  const counts = $derived(result ? categoryCounts(result) : null);
  const live = $derived(new Set(availableSections(gates).map((s) => s.id)));
  const home = Object.fromEntries(SECTIONS.map((s) => [s.id, s.category])) as Record<SectionId, CategoryId>;
  const vis = (id: SectionId) => live.has(id) && (result ? showSection(result, id) : home[id] === current);
  const row = (s: SectionId, e: string) => showEntry(result, s, e);
  const hit = (s: SectionId, e: string) => isHit(result, s, e);
  const currentTitle = $derived(categories.find((c) => c.id === current)?.title);
  let bodyEl: HTMLElement | undefined;

  function pick(id: CategoryId) {
    query = '';
    cat = id;
    bodyEl?.scrollTo?.({ top: 0 });
  }
  function onkey(e: KeyboardEvent) {
    if (e.key !== 'Escape') return;
    const action = escapeAction(query, phone, current);
    if (action === 'close') return;
    e.stopPropagation();
    if (action === 'clear') query = '';
    else cat = null;
    searchEl?.focus();
  }

</script>

<Modal title={t('settings.title')} {onclose} width={780}>
  <div class="settings" class:phone data-page={page} onkeydown={onkey} role="presentation">
    <nav class="side" aria-label={t('settings.title')}>
      <label class="search">
        <Search size={14} />
        <input bind:this={searchEl} bind:value={query} type="search" placeholder={t('settings.search')} aria-label={t('settings.search')} autocomplete="off" spellcheck="false" />
      </label>
      <ul class="cats">
        {#each categories as c (c.id)}
          {@const n = counts?.[c.id] ?? 0}
          <li>
            <button class="cat" class:on={!result && current === c.id} class:dim={!!result && !n} aria-current={!result && current === c.id ? 'page' : undefined} onclick={() => pick(c.id)}>
              <span>{t(c.title)}</span>
              {#if result && n}<em>{n}</em>{/if}
              {#if phone}<ChevronRight size={16} />{/if}
            </button>
          </li>
        {/each}
      </ul>
    </nav>

    <div class="body" bind:this={bodyEl}>
      {#if phone && page === 'section' && currentTitle}
        <button class="back" onclick={() => (cat = null)}><ChevronLeft size={16} />{t('settings.back')}<strong>{t(currentTitle)}</strong></button>
      {/if}
      {#if result && !result.count}
        <p class="empty" role="status">{t('settings.noResults', { query: query.trim() })}</p>
      {/if}

      {#if vis('appearance')}
        <section>
          <h3>{t('settings.appearance')}</h3>
          {#if row('appearance', 'theme')}
            <div class="row" class:hit={hit('appearance', 'theme')}>
              <span>{t('settings.theme')}</span>
              <div class="seg themes" role="radiogroup" aria-label={t('settings.theme')}>
                {#each themes as th}
                  <button role="radio" aria-checked={settings.theme === th} class:on={settings.theme === th} onclick={() => saveSettings({ theme: th })}>{t(themeKey[th])}</button>
                {/each}
              </div>
            </div>
          {/if}
          {#if row('appearance', 'language')}
            <div class="row" class:hit={hit('appearance', 'language')}>
              <span>{t('settings.language')}</span>
              <select aria-label={t('settings.language')} value={settings.locale} onchange={(e) => saveSettings({ locale: e.currentTarget.value })}>
                {#each locales as code}
                  <option value={code}>{localeName(code)}</option>
                {/each}
              </select>
            </div>
          {/if}
          {#if row('appearance', 'palettes')}
            {#each modes as m}
              <div class="row" class:hit={hit('appearance', 'palettes')}>
                <span>{t(m === 'dark' ? 'settings.palette.dark' : 'settings.palette.light')}</span>
                <div class="palette-ctl">
                  <select aria-label={t(m === 'dark' ? 'settings.palette.dark' : 'settings.palette.light')} value={presetOf(m)} onchange={(e) => choosePreset(m, e.currentTarget.value)}>
                    {#each presetsFor(m) as b}
                      <option value={b.id}>{t(b.label)}</option>
                    {/each}
                    {#each settings.customPresets.filter((p) => p.mode === m) as p (p.id)}
                      <option value={p.id}>{p.name}</option>
                    {/each}
                  </select>
                  <button class="btn" onclick={() => newPreset(m)}>{t('settings.palette.new')}</button>
                  {#if customOf(m)}
                    <button class="btn" aria-pressed={draft?.id === customOf(m)?.id} onclick={() => (draft?.id === customOf(m)?.id ? closeEditor() : openEditor(customOf(m)!.id))}>{t('review.edit')}</button>
                    <button class="btn" onclick={() => removePreset(customOf(m)!.id)}>{t('common.delete')}</button>
                  {/if}
                </div>
              </div>
            {/each}
            {#if draft}
              <div class="editor" role="group" aria-label={t('review.edit')}>
                <label class="row stacked">
                  <span>{t('ws.name')}</span>
                  <input value={draft.name} maxlength="40" spellcheck="false" oninput={(e) => { if (draft) draft.name = e.currentTarget.value; touchDraft(); }} />
                </label>
                <div class="edit-body">
                  <div class="colors">
                    {#each COLOR_TOKENS as k}
                      <label>
                        <input type="color" value={draft.colors[k]} oninput={(e) => pickColor(k, e.currentTarget.value)} />
                        <span>{t(`settings.color.${k}`)}</span>
                      </label>
                    {/each}
                  </div>
                  <div class="preview" aria-hidden="true" style:background={draft.colors.bg} style:color={draft.colors.text} style:border-color={draft.colors.border}>
                    <strong>{draft.name}</strong>
                    <span style:color={draft.colors['text-2']}>{t('settings.color.text-2')}</span>
                    <div class="card" style:background={draft.colors.surface} style:border-color={draft.colors.border}>
                      <span>{t('settings.color.surface')}</span>
                      <button class="accent" tabindex="-1" style:background={draft.colors.accent} style:color={readableOn(draft.colors.accent)}>{t('settings.color.accent')}</button>
                    </div>
                  </div>
                </div>
                {#each warnings as w}
                  <p class="warn" role="status">{t('settings.palette.lowContrast', { fg: t(`settings.color.${w.fg}`), bg: t(`settings.color.${w.bg}`), ratio: w.ratio.toFixed(1) })}</p>
                {/each}
                <button class="btn" onclick={closeEditor}>{t('tour.done')}</button>
              </div>
            {/if}
          {/if}
        </section>
      {/if}

      {#if vis('terminal')}
        <section>
          <h3>{t('settings.terminal')}</h3>
          {#if row('terminal', 'fontFamily')}
            <label class="row stacked" class:hit={hit('terminal', 'fontFamily')}>
              <span>{t('settings.fontFamily')}<small>{t('settings.fontFamilyHint')}</small></span>
              <input class="mono" list="term-fonts" value={settings.terminalFont} placeholder={BUNDLED_FONT} spellcheck="false" onchange={(e) => saveSettings({ terminalFont: e.currentTarget.value.trim() })} />
              <datalist id="term-fonts">
                {#each FONT_SUGGESTIONS as f}<option value={f}></option>{/each}
              </datalist>
            </label>
          {/if}
          {#if row('terminal', 'fontSize')}
            <label class="row" class:hit={hit('terminal', 'fontSize')}>
              <span>{t('settings.fontSize')}</span>
              <input type="number" min={FONT_SIZE_MIN} max={FONT_SIZE_MAX} value={settings.fontSize} onchange={(e) => commitNumber(e.currentTarget, (v) => clampFinite(v, FONT_SIZE_MIN, FONT_SIZE_MAX), (fontSize) => saveSettings({ fontSize }))} />
            </label>
          {/if}
          {#if row('terminal', 'lineHeight')}
            <label class="row" class:hit={hit('terminal', 'lineHeight')}>
              <span>{t('settings.lineHeight')}</span>
              <input type="number" min="1" max="2" step="0.05" value={settings.lineHeight} onchange={(e) => commitNumber(e.currentTarget, clampLineHeight, (lineHeight) => saveSettings({ lineHeight }))} />
            </label>
          {/if}
          {#if row('terminal', 'scrollback')}
            <label class="row" class:hit={hit('terminal', 'scrollback')}>
              <span>{t('settings.scrollback')}<small>{t('settings.scrollbackHint')}</small></span>
              <input type="number" min={MIN_SCROLLBACK_LINES} max={MAX_SCROLLBACK_LINES} step="1000" value={settings.scrollbackLines} onchange={(e) => commitNumber(e.currentTarget, clampScrollback, (scrollbackLines) => saveSettings({ scrollbackLines }))} />
            </label>
          {/if}
          {#if row('terminal', 'gpuTerminal')}
            <label class="row" class:hit={hit('terminal', 'gpuTerminal')}>
              <span>{t('settings.gpuTerminal')}<small>{t('settings.gpuTerminalHint')}</small></span>
              <input type="checkbox" class="switch" checked={settings.gpuTerminal} onchange={(e) => saveSettings({ gpuTerminal: e.currentTarget.checked })} />
            </label>
          {/if}
          {#if row('terminal', 'kittyGraphics')}
            <label class="row" class:hit={hit('terminal', 'kittyGraphics')}>
              <span>{t('settings.kittyGraphics')}<small>{t('settings.kittyGraphicsHint')}</small></span>
              <input type="checkbox" class="switch" checked={settings.kittyGraphics} onchange={(e) => saveSettings({ kittyGraphics: e.currentTarget.checked })} />
            </label>
          {/if}
          {#if row('terminal', 'shiftEnter')}
            <label class="row" class:hit={hit('terminal', 'shiftEnter')}>
              <span>{t('settings.shiftEnterNewline')}<small>{t('settings.shiftEnterNewlineHint')} <code>bindkey '^[^M' self-insert-unmeta</code></small></span>
              <input type="checkbox" class="switch" checked={settings.shiftEnterNewline} onchange={(e) => saveSettings({ shiftEnterNewline: e.currentTarget.checked })} />
            </label>
          {/if}
        </section>
      {/if}

      {#if vis('keyboard')}
        <section>
          <h3 class="with-action">
            {t('settings.keyboard')}
            <button class="icon-btn" aria-label={t('keys.title')} title={t('keys.title')} onclick={() => app.open('shortcuts')}>?</button>
          </h3>
          {#if !isMac && row('keyboard', 'ctrlW')}
            <label class="row" class:hit={hit('keyboard', 'ctrlW')}>
              <span>{t('settings.ctrlWClosesTab')}<small>{t('settings.ctrlWClosesTabHint')}</small></span>
              <input type="checkbox" class="switch" checked={settings.ctrlWClosesTab} onchange={(e) => saveSettings({ ctrlWClosesTab: e.currentTarget.checked })} />
            </label>
          {/if}
          {#if row('keyboard', 'newTabShell')}
            <label class="row" class:hit={hit('keyboard', 'newTabShell')}>
              <span>{t('settings.newTabShell')}<small>{t('settings.newTabShellHint')}</small></span>
              <input type="checkbox" class="switch" checked={settings.newTabShell} onchange={(e) => saveSettings({ newTabShell: e.currentTarget.checked })} />
            </label>
          {/if}
          {#if row('keyboard', 'wrapTabs')}
            <label class="row" class:hit={hit('keyboard', 'wrapTabs')}>
              <span>{t('settings.wrapTabs')}<small>{t('settings.wrapTabsHint')}</small></span>
              <input type="checkbox" class="switch" checked={settings.wrapTabs} onchange={(e) => saveSettings({ wrapTabs: e.currentTarget.checked })} />
            </label>
          {/if}
        </section>
      {/if}

      {#if vis('links')}
        <section>
          <h3>{t('settings.links')}</h3>
          {#if row('links', 'linkTarget')}
            <label class="row" class:hit={hit('links', 'linkTarget')}>
              <span>{t('settings.linkTarget')}{#if !phoneLinks}<small>{t('settings.linkTargetHint', { mod: isMac ? '⌘' : 'Ctrl' })}</small>{/if}</span>
              <select value={linkValue} onchange={(e) => setLink(e.currentTarget.value)}>
                <option value="overseer">{t('settings.linkTarget.overseer')}</option>
                <option value="default">{t('settings.linkTarget.default')}</option>
                {#if !phoneLinks}
                  {#each browsers.list ?? [] as b (b.id)}<option value="browser:{b.id}">{b.name}</option>{/each}
                  {#if settings.linkTarget === 'browser' && !browsers.list?.some((b) => b.id === settings.linkBrowser)}<option value="browser:{settings.linkBrowser}">{settings.linkBrowser}</option>{/if}
                {/if}
              </select>
            </label>
          {/if}
          {#if row('links', 'linkAsk')}
            <label class="row" class:hit={hit('links', 'linkAsk')}>
              <span>{t('settings.linkAsk')}<small>{t('settings.linkAskHint')}</small></span>
              <input type="checkbox" class="switch" checked={settings.linkAsk} onchange={(e) => saveSettings({ linkAsk: e.currentTarget.checked })} />
            </label>
          {/if}
        </section>
      {/if}

      {#if vis('defaults')}
        <section>
          <h3>{t('settings.defaults')}</h3>
          {#if row('defaults', 'defaultAgent')}
            <div class="row" class:hit={hit('defaults', 'defaultAgent')}>
              <span>{t('settings.defaultAgent')}</span>
              <div class="ctl">
                <AgentPicker {agents} value={settings.defaultAgent} label={t('settings.defaultAgent')} onchange={setAgent} />
              </div>
            </div>
          {/if}
          {#if row('defaults', 'autoApprove')}
            <div class="row" class:hit={hit('defaults', 'autoApprove')} data-tour="auto-approve">
              <span>{t('settings.autoApprove')}<small>{autoApproveLoaded ? t('settings.autoApproveHint') : t('settings.autoApproveConnect')}</small></span>
              {#if autoApproveAgents.length}
                <input type="checkbox" class="switch" aria-label={t('settings.autoApproveAll')} checked={autoApproveAll === 'on'} indeterminate={autoApproveAll === 'mixed'} disabled={!autoApproveLoaded || autoApproveBusy !== null} onchange={(e) => setAllAutoApprove(e.currentTarget)} />
              {:else}
                <span></span>
              {/if}
            </div>
            {#each autoApproveAgents as agent (agent.id)}
              <label class="row nested" class:hit={hit('defaults', 'autoApprove')}>
                <span>{agent.name}{#if agent.id === 'maki'}<small>{t('settings.autoApproveMaki')}</small>{/if}</span>
                <input type="checkbox" class="switch" checked={autoApprove[agent.id]} disabled={!autoApproveLoaded || autoApproveBusy !== null} onchange={(e) => setAgentAutoApprove(agent.id, e.currentTarget)} />
              </label>
            {/each}
            {#if autoApproveLoaded && app.agents.some((agent) => agent.id === 'pi')}
              <div class="row nested"><span>Pi<small>{t('settings.autoApprovePi')}</small></span></div>
            {/if}
          {/if}
          {#if hasModel(info) && row('defaults', 'defaultModel')}
            <div class="row" class:hit={hit('defaults', 'defaultModel')}>
              <span>{t('settings.defaultModel')}</span>
              <div class="ctl">
                <ModelField agent={info} value={settings.defaultModel} label={t('settings.defaultModel')} onchange={(v) => saveSettings({ defaultModel: v })} />
              </div>
            </div>
          {/if}
          {#if efforts.length && row('defaults', 'defaultEffort')}
            <div class="row" class:hit={hit('defaults', 'defaultEffort')}>
              <span>{t('settings.defaultEffort')}</span>
              <div class="seg" role="radiogroup" aria-label={t('settings.defaultEffort')}>
                {#each efforts as e}
                  <button role="radio" aria-checked={settings.defaultEffort === e} class:on={settings.defaultEffort === e} onclick={() => saveSettings({ defaultEffort: e })}>{t(`effort.${e}`)}</button>
                {/each}
              </div>
            </div>
          {/if}
          {#if row('defaults', 'autoConcurrency')}
            <label class="row" class:hit={hit('defaults', 'autoConcurrency')}>
              <span>{t('settings.autoConcurrency')}<small>{t('settings.autoConcurrencyHint')}</small></span>
              <input type="number" min="1" max="16" value={settings.autoConcurrency} onchange={(e) => commitNumber(e.currentTarget, (v) => clampFinite(v, 1, 16), (v) => setAutoConcurrency(e.currentTarget, v))} />
            </label>
          {/if}
          {#if row('defaults', 'autoOrganize')}
            <label class="row" class:hit={hit('defaults', 'autoOrganize')}>
              <span>{t('settings.autoOrganize')}<small>{t('settings.autoOrganizeHint')}</small></span>
              <input type="checkbox" class="switch" checked={settings.autoOrganize} onchange={(e) => setAutoOrganize(e.currentTarget.checked)} />
            </label>
          {/if}
          {#if row('defaults', 'agentTasks')}
            <label class="row" class:hit={hit('defaults', 'agentTasks')}>
              <span>{t('settings.agentTasks')}<small>{t('settings.agentTasksHint')}</small></span>
              <input type="checkbox" class="switch" data-tour="agent-tasks" checked={settings.agentTasks} onchange={(e) => setAgentTasks(e.currentTarget.checked)} />
            </label>
          {/if}
          {#if row('defaults', 'proofImages')}
            <label class="row" class:hit={hit('defaults', 'proofImages')}>
              <span>{t('settings.proofImages')}<small>{t('settings.proofImagesHint')}</small></span>
              <input type="checkbox" class="switch" data-tour="proof-images" checked={settings.proofImagesInPr} onchange={(e) => setProofImages(e.currentTarget.checked)} />
            </label>
          {/if}
        </section>
      {/if}

      {#if vis('voice')}
        <section data-tour="voice">
          <h3>{t('settings.voice')}</h3>
          <p class="faint hint">{t('settings.voiceHint')}</p>
          {#if row('voice', 'voiceAutostart')}
            <label class="row" class:hit={hit('voice', 'voiceAutostart')}>
              <span>{t('settings.voiceAutostart')}</span>
              <input type="checkbox" class="switch" checked={!!settings.voiceAutostart} onchange={(e) => saveSettings({ voiceAutostart: e.currentTarget.checked })} />
            </label>
          {/if}
          {#if row('voice', 'voiceBackground')}
            <label class="row" class:hit={hit('voice', 'voiceBackground')}>
              <span>{t('settings.voiceBackground')}<small>{t('settings.voiceBackgroundHint')}</small></span>
              <input type="checkbox" class="switch" checked={!!settings.voiceBackground} onchange={(e) => saveSettings({ voiceBackground: e.currentTarget.checked })} />
            </label>
          {/if}
          {#if row('voice', 'voiceSpeak')}
            <label class="row" class:hit={hit('voice', 'voiceSpeak')}>
              <span>{t('settings.voiceSpeak')}<small>{t('settings.voiceSpeakHint')}</small></span>
              <input type="checkbox" class="switch" checked={settings.voiceSpeak ?? true} onchange={(e) => saveSettings({ voiceSpeak: e.currentTarget.checked })} />
            </label>
          {/if}
          {#if row('voice', 'voiceSilence')}
            <label class="row" class:hit={hit('voice', 'voiceSilence')}>
              <span>{t('settings.voiceSilence')}</span>
              <input type="number" min="400" max="3000" step="100" value={settings.voiceSilenceMs ?? 900} onchange={(e) => commitNumber(e.currentTarget, (v) => clampFinite(v, 400, 3000), (voiceSilenceMs) => saveSettings({ voiceSilenceMs }))} />
            </label>
          {/if}
          {#if row('voice', 'voiceStt') && isWebBuild()}
            <p class="faint hint" class:hit={hit('voice', 'voiceStt')}>{t('settings.voiceSttWeb')}</p>
          {:else if row('voice', 'voiceStt')}
            <label class="row" class:hit={hit('voice', 'voiceStt')}>
              <span>{t('settings.voiceStt')}</span>
              <select class="ctl" value={settings.voiceStt ?? 'auto'} onchange={(e) => saveSettings({ voiceStt: e.currentTarget.value as 'auto' | 'browser' | 'endpoint' })}>
                <option value="auto">{t('settings.voiceStt.auto')}</option>
                <option value="browser">{t('settings.voiceStt.browser')}</option>
                <option value="endpoint">{t('settings.voiceStt.endpoint')}</option>
              </select>
            </label>
            <label class="row" class:hit={hit('voice', 'voiceStt')}>
              <span>{t('settings.voiceSttUrl')}<small>{t('settings.voiceSttUrlHint')}</small></span>
              <input class="ctl" type="url" placeholder="http://127.0.0.1:8080/v1/audio/transcriptions" value={settings.voiceSttUrl ?? ''} onchange={(e) => saveSettings({ voiceSttUrl: e.currentTarget.value.trim() })} />
            </label>
            <div class="row">
              <span>{sttFound === null ? t('settings.voiceSttDetectHint') : sttFound ? t('settings.voiceSttFound') : t('settings.voiceSttNone')}</span>
              <button class="btn" onclick={detectVoiceStt}>{t('settings.voiceSttDetect')}</button>
            </div>
            <label class="row" class:hit={hit('voice', 'voiceStt')}>
              <span>{t('settings.voiceSttModel')}</span>
              <input class="ctl" type="text" value={settings.voiceSttModel ?? 'whisper-1'} onchange={(e) => saveSettings({ voiceSttModel: e.currentTarget.value.trim() })} />
            </label>
            <label class="row" class:hit={hit('voice', 'voiceStt')}>
              <span>{t('settings.voiceSttKey')}</span>
              <input class="ctl" type="password" autocomplete="off" value={settings.voiceSttKey ?? ''} onchange={(e) => saveSettings({ voiceSttKey: e.currentTarget.value.trim() })} />
            </label>
          {/if}
        </section>
      {/if}

      {#if vis('profiles') && app.profiles}
        <section>
          <h3>{t('profile.title')}</h3>
          {#if row('profiles', 'profileDefault')}
            <label class="row" class:hit={hit('profiles', 'profileDefault')}>
              <span>{t('profile.globalDefault')}<small>{t('profile.globalHint')}</small></span>
              <select
                class="ctl"
                value={app.profiles.default || 'none'}
                onchange={(e) => app.saveProfiles({ default: e.currentTarget.value === 'none' ? '' : e.currentTarget.value }).catch((err) => app.notify(errorText(err), 'error'))}
              >
                <option value="none">{t('profile.none')}</option>
                {#each app.profiles.profiles as p (p.id)}<option value={p.id}>{p.name}</option>{/each}
              </select>
            </label>
          {/if}
          {#if row('profiles', 'profileEdit')}
            <div class="row" class:hit={hit('profiles', 'profileEdit')}>
              <span>{t('profile.editTitle')}<small>{t('profile.editHint')}</small></span>
              <button class="btn" onclick={() => app.open('profiles')}>{t('profile.edit')}</button>
            </div>
          {/if}
        </section>
      {/if}

      {#if vis('hooks') && hooks.status}
        <section>
          <h3>{t('hooks.title')}</h3>
          <p class="faint hint">{t('hooks.hint')}</p>
          {#each hookRows as h (h.agent)}
            <label class="row">
              <span>{h.name}<small>{hookDetail(h)}</small></span>
              <input
                type="checkbox"
                class="switch"
                checked={h.installed}
                disabled={hooks.busy || (!h.configured && !h.installed)}
                title={h.path}
                onchange={(e) => setHooks([h.agent], e.currentTarget.checked)}
              />
            </label>
          {/each}
          {#each hooks.status.agents.filter((a) => a.mechanism === 'polling') as h (h.agent)}
            <div class="row">
              <span>{h.name}<small>{t('hooks.mech.polling')}</small></span>
            </div>
          {/each}
        </section>
      {/if}

      {#if vis('skills')}
        <section>
          <h3>{t('skills.title')}</h3>
          <p class="faint hint">{t('skills.hint')}</p>
          {#each SKILLS as sk (sk.id)}
            {@const targets = installTargets(sk.id, app.agents)}
            {@const picked = targets.find((a) => a.id === skillAgent[sk.id]) ?? targets[0]}
            <div class="row skill">
              <span>{sk.name}<small>{t(`skills.${sk.id}`)}</small></span>
              {#if picked}
                <span class="skill-actions">
                  <select aria-label={`${sk.name} ${t('task.agent')}`} value={picked.id} onchange={(e) => (skillAgent[sk.id] = e.currentTarget.value)}>
                    {#each targets as a (a.id)}<option value={a.id}>{a.name}</option>{/each}
                  </select>
                  <button class="btn" disabled={skillBusy} onclick={() => installSkill(sk.id, picked)}>{t('hooks.install')}</button>
                </span>
              {:else}
                <small class="faint">{t('skills.none')}</small>
              {/if}
            </div>
          {/each}
        </section>
      {/if}

      {#if vis('usage')}
        <section>
          <h3>{t('settings.usage.claude')}</h3>
          {#if row('usage', 'claudeLimits')}
            <label class="row" class:hit={hit('usage', 'claudeLimits')}>
              <span>{t('settings.fetchClaudeLimits')}<small>{t('settings.fetchClaudeLimitsHint')}</small></span>
              <input type="checkbox" class="switch" checked={settings.fetchClaudeLimits} onchange={(e) => saveSettings({ fetchClaudeLimits: e.currentTarget.checked })} />
            </label>
          {/if}
          {#if statusline && row('usage', 'statusline')}
            <label class="row" class:hit={hit('usage', 'statusline')}>
              <span
                >{t('settings.statusline')}<small
                  >{t('settings.statuslineHint')}{statusline.command ? ` ${t('settings.statuslineWraps', { cmd: statusline.command })}` : ''}</small
                ></span
              >
              <input type="checkbox" class="switch" checked={statusline.installed} disabled={statuslineBusy} title={statusline.path} onchange={(e) => setStatusline(e.currentTarget.checked)} />
            </label>
          {/if}
        </section>
      {/if}

      {#if vis('usageCodex')}
        <section>
          <h3>{t('settings.usage.codex')}</h3>
          {#if row('usageCodex', 'codexLimits')}
            <div class="row" class:hit={hit('usageCodex', 'codexLimits')}>
              <span>{t('settings.codexLimits')}<small>{t('settings.codexLimitsHint')}</small></span>
            </div>
          {/if}
        </section>
      {/if}

      {#if vis('usageGemini')}
        <section>
          <h3>{t('settings.usage.gemini')}</h3>
          {#if row('usageGemini', 'geminiTokens')}
            <div class="row" class:hit={hit('usageGemini', 'geminiTokens')}>
              <span>{t('settings.geminiTokens')}<small>{t('settings.geminiTokensHint')}</small></span>
            </div>
          {/if}
        </section>
      {/if}

      {#if vis('notifications')}<NotificationSettings row={(e) => row('notifications', e)} hit={(e) => hit('notifications', e)} />{/if}

      {#if vis('hosts')}
        <section>
          <h3>{t('settings.hosts')}</h3>
          {#if !app.mobile && row('hosts', 'hostWindows')}
            <div class="row stacked" class:hit={hit('hosts', 'hostWindows')}>
              <span>{t('settings.hostWindows')}</span>
              <div class="host-modes" role="radiogroup" aria-label={t('settings.hostWindows')}>
                {#each [['shared', 'settings.hostShared'], ['separate', 'settings.hostSeparate']] as const as [mode, label] (mode)}
                  <label class="host-mode" class:on={settings.hostWindows === mode}>
                    <input type="radio" name="host-windows" value={mode} checked={settings.hostWindows === mode} onchange={() => (saveSettings({ hostWindows: mode }), mode === 'shared' && void app.addLocal())} />
                    <span><b>{t(label)}</b></span>
                  </label>
                {/each}
              </div>
              {#if Object.keys(settings.hostChoice).length}
                <button class="btn" onclick={() => saveSettings({ hostChoice: {} })}>{t('settings.hostChoiceForget', { n: Object.keys(settings.hostChoice).length })}</button>
              {/if}
            </div>
          {/if}
          {#if !app.mobile && row('hosts', 'hostAsk')}
            <label class="row" class:hit={hit('hosts', 'hostAsk')}>
              <span>{t('settings.hostAsk')}</span>
              <input type="checkbox" class="switch" checked={settings.hostAsk} onchange={(e) => saveSettings({ hostAsk: e.currentTarget.checked })} />
            </label>
          {/if}
          {#if !app.mobile && row('hosts', 'hostReconnect')}
            <label class="row" class:hit={hit('hosts', 'hostReconnect')}>
              <span>{t('settings.hostReconnect')}</span>
              <input type="checkbox" class="switch" checked={settings.hostReconnect} onchange={(e) => saveSettings({ hostReconnect: e.currentTarget.checked })} />
            </label>
          {/if}
          {#if row('hosts', 'hosts')}
            {#if settings.recentHosts.length}
              <ul class="hosts">
                {#each settings.recentHosts as h (h.host)}
                  <li>
                    <span class="mono">{h.host}</span>
                    {#if h.host && h.host in (settings.agentForward ?? {})}
                      <label class="agent-forward">
                        <span class="faint">{t('settings.agentForward')}</span>
                        <input type="checkbox" class="switch" checked={settings.agentForward?.[h.host]} onchange={(e) => void setAgentForward(app, h.host!, e.currentTarget.checked)} />
                      </label>
                    {/if}
                    <button class="icon-btn" aria-label={t('settings.removeHost')} title={t('settings.removeHost')} onclick={() => forgetHost(h.host)}><X size={14} /></button>
                  </li>
                {/each}
              </ul>
            {:else}
              <p class="faint">{t('common.none')}</p>
            {/if}
          {/if}
          {#if row('hosts', 'serverBinDir')}
            <label class="row stacked" class:hit={hit('hosts', 'serverBinDir')}>
              <span>{t('settings.serverBinDir')}<small>{t('settings.serverBinDirHint')}</small></span>
              <input class="mono" value={settings.serverBinDir} placeholder="~/overseer/dist" spellcheck="false" onchange={(e) => saveSettings({ serverBinDir: e.currentTarget.value.trim() })} />
            </label>
          {/if}
        </section>
      {/if}

      {#if vis('server')}<ServerSettings row={(e) => row('server', e)} hit={(e) => hit('server', e)} />{/if}
      {#if vis('updater')}<UpdateSettings row={(e) => row('updater', e)} hit={(e) => hit('updater', e)} />{/if}
      {#if apkSettings && vis('apk')}{#await apkSettings() then { default: ApkUpdateSettings }}<ApkUpdateSettings row={(e) => row('apk', e)} hit={(e) => hit('apk', e)} />{/await}{/if}

      {#if vis('tour')}
        <section>
          <h3>{tt('section')}</h3>
          {#if row('tour', 'tour')}
            <div class="row" class:hit={hit('tour', 'tour')}>
              <span>{tt('again')}<small>{tt('againHint')}</small></span>
              <button class="btn" onclick={() => replayTour()}>{tt('take')}</button>
            </div>
          {/if}
          {#if row('tour', 'organize')}
            <div class="row" class:hit={hit('tour', 'organize')}>
              <span>{t('org.title')}<small>{t('org.helpHint')}</small></span>
              <button class="btn" disabled={!app.connected} onclick={() => (onclose(), organizer.show())}>{t('org.nudgeAction')}</button>
            </div>
          {/if}
        </section>
      {/if}

      {#if vis('diag')}
        <section>
          <h3>{dt('section')}</h3>
          <div class="row" class:hit={hit('diag', 'diag')}>
            <span>{dt('show')}<small>{dt('sectionHint')}</small></span>
            <button class="btn" onclick={() => diag.open('live')}>{dt('show')}</button>
          </div>
        </section>
      {/if}

      {#if vis('switchboard')}
        <section>
          <h3>{t('switchboard.section')}</h3>
          <div class="row" class:hit={hit('switchboard', 'switchboard')}>
            <span>{t('switchboard.title')}<small>{t('switchboard.settingsHint')}</small></span>
            <button class="btn" data-tour="switchboard" onclick={() => app.open('switchboardImport', 'settings')}>{t('switchboard.run')}</button>
          </div>
        </section>
      {/if}

      {#if vis('feedback')}
        <section>
          <h3>{ft('section')}</h3>
          {#if row('feedback', 'feedback')}
            <div class="row" class:hit={hit('feedback', 'feedback')}>
              <span>{ft('title')}<small>{ft('sectionHint')}</small></span>
              <button class="btn" onclick={() => feedback.show()}>{ft('button')}</button>
            </div>
            <label class="row stacked" class:hit={hit('feedback', 'feedback')}>
              <span>{ft('repo')}<small>{ft('repoHint')}</small></span>
              <input class="mono" value={settings.feedbackRepo ?? ''} placeholder={DEFAULT_REPO} spellcheck="false" onchange={(e) => saveSettings({ feedbackRepo: e.currentTarget.value.trim() || undefined })} />
            </label>
          {/if}
          {#if row('feedback', 'feedbackAgent')}
            <div class="row" class:hit={hit('feedback', 'feedbackAgent')}>
              <span>{ft('agent')}<small>{ft('agentHint')}</small></span>
              <div class="ctl">
                <AgentPicker {agents} value={settings.feedbackAgent ?? settings.defaultAgent} label={ft('agent')} onchange={setFeedbackAgent} />
              </div>
            </div>
          {/if}
          {#if row('feedback', 'privacy')}
            <div class="row" class:hit={hit('feedback', 'privacy')}>
              <span>{ft('privacy')}<small>{ft('privacyHint')}</small></span>
              <button class="btn" onclick={() => openExternal(PRIVACY_URL).catch((e) => app.notify(errorText(e), 'error'))}>{ft('openLink')}</button>
            </div>
          {/if}
        </section>
      {/if}
    </div>
  </div>
</Modal>

<style>
  .host-modes {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(200px, 1fr));
    gap: 8px;
    width: 100%;
  }
  .host-mode {
    display: flex;
    align-items: flex-start;
    gap: 8px;
    padding: 10px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    cursor: pointer;
  }
  .host-mode.on {
    border-color: var(--accent);
    background: var(--accent-soft);
  }
  .host-mode input {
    margin-top: 2px;
    accent-color: var(--accent);
  }
  .host-mode b {
    display: block;
    font-weight: 600;
    color: var(--text);
  }
  .settings {
    display: grid;
    grid-template-columns: 188px minmax(0, 1fr);
    height: min(520px, calc(76vh - 64px));
    margin: 0 -16px -16px;
    border-top: 1px solid var(--border);
  }
  .side {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 10px 8px;
    border-right: 1px solid var(--border);
    background: var(--bg-subtle);
    overflow: auto;
  }
  .search {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 0 8px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
    color: var(--text-3);
  }
  .search:focus-within {
    border-color: var(--accent);
  }
  .search input {
    flex: 1;
    min-width: 0;
    border: 0;
    background: none;
    box-shadow: none;
    outline: none;
    padding: 6px 0;
  }
  .cats {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .cat {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    width: 100%;
    padding: 6px 10px;
    border-radius: var(--radius);
    text-align: left;
    color: var(--text-2);
  }
  .cat:hover {
    background: var(--surface);
  }
  .cat.on {
    background: var(--surface);
    color: var(--text);
    box-shadow: 0 0 0 1px var(--border);
  }
  .cat.dim {
    opacity: 0.45;
  }
  .cat em {
    font-style: normal;
    font-size: var(--fs-xs);
    color: var(--accent);
  }
  .body {
    min-width: 0;
    padding: 4px 16px 16px;
    overflow: auto;
  }
  .empty {
    margin: 24px 0;
    text-align: center;
    color: var(--text-3);
  }
  .row.hit {
    margin: 0 -8px;
    padding: 4px 8px;
    border-radius: var(--radius);
    background: color-mix(in srgb, var(--accent) 10%, transparent);
  }
  .back {
    display: flex;
    align-items: center;
    gap: 4px;
    width: 100%;
    padding: 8px 0;
    color: var(--text-2);
  }
  .back strong {
    margin-left: auto;
    color: var(--text);
  }
  .settings.phone {
    display: flex;
    flex-direction: column;
    height: calc(90dvh - 72px);
    margin: 0 -16px;
  }
  .settings.phone .side {
    flex: none;
    border-right: 0;
    background: none;
    overflow: visible;
  }
  .settings.phone[data-page='list'] .side {
    flex: 1;
    overflow: auto;
  }
  .settings.phone .body {
    flex: 1;
    min-height: 0;
  }
  .settings.phone[data-page='list'] .body,
  .settings.phone[data-page='section'] .side {
    display: none;
  }
  .settings.phone[data-page='results'] .cats {
    display: none;
  }
  .settings.phone .cat {
    padding: 0 10px;
    min-height: var(--touch);
  }
  .settings.phone .search {
    min-height: var(--touch);
  }
  .colors {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(150px, 1fr));
    gap: 6px 12px;
    padding: 4px 0 8px;
  }
  .colors label {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: var(--fs-md);
  }
  .colors input {
    flex: none;
    width: 28px;
    height: 24px;
    min-height: 0;
    padding: 0;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius);
    background: none;
    cursor: pointer;
  }
  section {
    padding: 10px 0 12px;
    border-bottom: 1px solid var(--border);
  }
  section:last-child {
    border-bottom: 0;
  }
  .hint {
    margin: 0 0 4px;
    font-size: var(--fs-sm);
  }
  h3.with-action {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }
  h3 .icon-btn {
    font-size: var(--fs-sm);
    font-weight: 600;
    width: 24px;
    height: 24px;
  }
  h3 {
    margin: 0 0 8px;
    font-size: var(--fs-xs);
    font-weight: 600;
    color: var(--text-3);
    text-transform: uppercase;
    letter-spacing: 0.04em;
  }
  .row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    min-height: 36px;
    padding: 4px 0;
  }
  .row.nested {
    padding-left: 16px;
    min-height: 32px;
  }
  .row.stacked {
    flex-direction: column;
    align-items: stretch;
    gap: 6px;
    margin-top: 8px;
  }
  .row > span {
    display: flex;
    flex-direction: column;
  }
  .row > span.skill-actions {
    flex-direction: row;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: 6px;
    flex-shrink: 0;
  }
  .row.skill > small {
    flex-shrink: 0;
    text-align: right;
  }
  small {
    color: var(--text-3);
    font-size: var(--fs-sm);
  }
  code {
    font-family: var(--mono);
    font-size: var(--fs-xs);
  }
  input[type='number'] {
    width: 72px;
  }
  .ctl {
    flex: 0 1 280px;
    min-width: 0;
  }
  .seg {
    display: inline-flex;
    padding: 2px;
    gap: 2px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--bg-subtle);
  }
  .themes {
    flex-wrap: wrap;
  }
  .palette-ctl {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    align-items: center;
    gap: 6px;
  }
  .edit-body {
    align-self: stretch;
    display: flex;
    flex-wrap: wrap;
    align-items: flex-start;
    gap: 8px 20px;
  }
  .edit-body .colors {
    grid-template-columns: 1fr;
    min-width: 170px;
  }
  .edit-body .preview {
    flex: 1;
    min-width: 200px;
    align-self: flex-start;
  }
  .editor {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 8px;
    padding: 4px 0 10px;
  }
  .editor .warn {
    margin: 0;
    font-size: var(--fs-sm);
    color: var(--st-paused);
  }
  .preview {
    align-self: stretch;
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 10px 12px;
    border: 1px solid;
    border-radius: var(--radius-lg);
    font-size: var(--fs-md);
  }
  .preview .card {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 8px 10px;
    border: 1px solid;
    border-radius: var(--radius);
  }
  .preview .accent {
    padding: 3px 10px;
    border: 0;
    border-radius: var(--radius);
    font: inherit;
  }
  .themes button {
    white-space: nowrap;
  }
  .seg button {
    padding: 3px 10px;
    border-radius: var(--radius-sm);
    color: var(--text-2);
    transition:
      background var(--ease),
      color var(--ease);
  }
  .seg button.on {
    background: var(--surface);
    color: var(--text);
    box-shadow: 0 0 0 1px var(--border);
  }
  .hosts {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .hosts li {
    display: flex;
    align-items: center;
    justify-content: space-between;
    min-height: 30px;
  }
  .hosts .mono {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .agent-forward {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-right: 8px;
  }
  :global(.phone) .row {
    min-height: var(--touch);
  }
</style>
