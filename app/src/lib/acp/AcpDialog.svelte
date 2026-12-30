<script lang="ts">
  import { acpApi } from './api';
  import '../i18n/parts/acp.use';
  import Trash2 from '@lucide/svelte/icons/trash-2';
  import Modal from '../components/ui/Modal.svelte';
  import { t, type Key } from '../i18n.svelte';
  import { app } from '../state.svelte';
  import { armedConfirm } from '../armed-confirm.svelte';
  import { acpTitles, forgetAcpFeed, titleOf } from './acp.svelte';
  import { daemonErrorText } from '../error-text';
  import { openAcpTab } from './open';
  import { defaultCwd, filterAgents, sortSessions } from './pick';
  import type { AcpAgent, AcpSession } from './types';

  let { onclose, mode = app.overlayArg === 'open' ? 'open' : 'new' }: { onclose: () => void; mode?: 'new' | 'open' } = $props();

  let agents = $state<AcpAgent[] | null>(null);
  let sessions = $state<AcpSession[] | null>(null);
  let error = $state('');
  let query = $state('');
  let chosen = $state('');
  let cwd = $state(
    defaultCwd({ selected: app.selected, lines: app.data.lines, terms: app.data.terms, workspace: app.currentWorkspace, projects: app.projects }),
  );
  let first = $state('');
  let busy = $state(false);
  let removing = $state<string | null>(null);
  const confirm = armedConfirm();

  const list = $derived(agents ? filterAgents(agents, query) : []);
  const pick = $derived(agents?.find((a) => a.id === chosen) ?? null);

  $effect(() => {
    if (mode === 'new') {
      acpApi()!
        .acpAgents()
        .then((l) => {
          agents = l;
          chosen = filterAgents(l, '')[0]?.id ?? '';
        })
        .catch((e) => (error = daemonErrorText(e)));
    } else {
      acpApi()!
        .acpSessions()
        .then((l) => (sessions = sortSessions(l)))
        .catch((e) => (error = t('acp.open.failed', { reason: daemonErrorText(e) })));
    }
  });

  async function start() {
    if (!pick || busy) return;
    if (!cwd.trim()) return void (error = t('acp.new.noFolder'));
    busy = true;
    error = '';
    try {
      const s = await acpApi()!.acpStart({ agent: pick.id, cwd: cwd.trim(), ...(first.trim() ? { text: first.trim() } : {}) });
      acpTitles.set(s.id, titleOf(s));
      openAcpTab(s.id);
      onclose();
    } catch (e) {
      error = t('acp.new.failed', { reason: daemonErrorText(e) });
    } finally {
      busy = false;
    }
  }

  function open(s: AcpSession) {
    acpTitles.set(s.id, titleOf(s));
    openAcpTab(s.id);
    onclose();
  }

  async function remove(s: AcpSession) {
    if (removing !== s.id) {
      removing = s.id;
      confirm.reset();
    }
    if (!confirm.press()) return;
    try {
      await acpApi()!.acpDelete(s.id);
      forgetAcpFeed(s.id);
      acpTitles.delete(s.id);
      sessions = sessions?.filter((x) => x.id !== s.id) ?? null;
    } catch (e) {
      error = daemonErrorText(e);
    } finally {
      confirm.reset();
      removing = null;
    }
  }

  const hint = (a: AcpAgent) => (a.installed ? '' : a.available ? t('acp.new.via', { via: a.via ?? '' }) : t('acp.new.install', { hint: a.install }));
</script>

{#snippet actions()}
  <button class="btn ghost" onclick={onclose}>{t('common.cancel')}</button>
  <button class="btn primary" disabled={!pick || busy} onclick={start}>{t('acp.new.start')}</button>
{/snippet}

<Modal title={t(mode === 'new' ? 'acp.new.title' : 'acp.open.title')} {onclose} width={560} footer={mode === 'new' ? actions : undefined}>
  {#if mode === 'new'}
    <form
      onsubmit={(e) => {
        e.preventDefault();
        void start();
      }}
    >
      <input class="search" type="search" placeholder={t('acp.new.search')} aria-label={t('acp.new.search')} bind:value={query} />
      <div class="agents" role="listbox" aria-label={t('acp.new.title')}>
        {#if !agents}
          <p class="faint">{t('acp.new.loading')}</p>
        {:else if !list.length}
          <p class="faint">{t('acp.new.none')}</p>
        {/if}
        {#each list as a (a.id)}
          <button type="button" class="agent" class:on={a.id === chosen} role="option" aria-selected={a.id === chosen} data-agent={a.id} onclick={() => (chosen = a.id)} ondblclick={start}>
            <span class="nm">{a.name}</span>
            {#if !a.installed && !a.available}<span class="tag bad">{t('acp.new.notInstalled')}</span>{/if}
            {#if hint(a)}<span class="hint faint">{hint(a)}</span>{/if}
          </button>
        {/each}
      </div>
      <label>
        <span>{t('acp.new.folder')}</span>
        <input class="mono" bind:value={cwd} list="acp-folders" spellcheck="false" autocapitalize="off" />
        <datalist id="acp-folders">{#each app.projects as p (p.path)}<option value={p.path}></option>{/each}</datalist>
      </label>
      <label>
        <span>{t('acp.new.first')}</span>
        <textarea rows="2" bind:value={first}></textarea>
      </label>
      {#if error}<em class="err" role="alert">{error}</em>{/if}
    </form>
  {:else}
    {#if error}<em class="err" role="alert">{error}</em>{/if}
    {#if !sessions && !error}
      <p class="faint">{t('acp.open.loading')}</p>
    {:else if sessions && !sessions.length}
      <p class="faint">{t('acp.open.empty')}</p>
    {/if}
    <ul class="sessions">
      {#each sessions ?? [] as s (s.id)}
        <li>
          <button class="open" data-session={s.id} onclick={() => open(s)}>
            <span class="nm">{titleOf(s)}</span>
            <span class="hint faint">{s.name ?? s.agent} · {t(`acp.state.${s.state}` as Key)} · {s.cwd}</span>
          </button>
          <button class="icon-btn del" class:armed={removing === s.id && confirm.armed} title={removing === s.id && confirm.armed ? t('acp.open.deleteConfirm') : t('acp.open.delete')} aria-label={removing === s.id && confirm.armed ? t('acp.open.deleteConfirm') : t('acp.open.delete')} onclick={() => remove(s)}>
            <Trash2 size={14} />
          </button>
        </li>
      {/each}
    </ul>
  {/if}
</Modal>

<style>
  form {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  label {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  label > span {
    font-size: var(--fs-sm);
    font-weight: 500;
    color: var(--text-2);
  }
  input,
  textarea {
    min-height: 32px;
    padding: 4px 8px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
    color: var(--text);
    font: var(--fs-md) var(--font);
  }
  .mono {
    font-family: var(--mono);
  }
  .agents {
    display: flex;
    flex-direction: column;
    max-height: 260px;
    overflow-y: auto;
    border: 1px solid var(--border);
    border-radius: var(--radius);
  }
  .agent,
  .open {
    display: flex;
    align-items: baseline;
    gap: 8px;
    min-height: 34px;
    padding: 4px 10px;
    border: 0;
    background: none;
    color: var(--text);
    text-align: left;
    cursor: pointer;
  }
  .agent.on,
  .agent:hover,
  .open:hover {
    background: var(--surface-hover);
  }
  .agent.on {
    box-shadow: inset 2px 0 0 var(--accent);
  }
  .nm {
    font-weight: 500;
  }
  .tag {
    font-size: var(--fs-sm);
    padding: 0 6px;
    border-radius: var(--radius-pill);
    background: var(--surface-active);
    flex: none;
    white-space: nowrap;
  }
  .tag.bad {
    color: var(--st-failed);
  }
  .hint {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: var(--fs-sm);
  }
  .err {
    font-style: normal;
    font-size: var(--fs-sm);
    color: var(--st-failed);
  }
  .sessions {
    margin: 0;
    padding: 0;
    list-style: none;
    display: flex;
    flex-direction: column;
    max-height: 60vh;
    overflow-y: auto;
  }
  .sessions li {
    display: flex;
    align-items: center;
  }
  .open {
    flex: 1;
    min-width: 0;
    flex-direction: column;
    align-items: flex-start;
    gap: 0;
  }
  .del.armed {
    color: var(--st-failed);
  }
  :global(.phone) .agent,
  :global(.phone) .open {
    min-height: 44px;
  }
</style>
