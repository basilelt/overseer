<script lang="ts">
  import { onMount } from 'svelte';
  import Modal from '../ui/Modal.svelte';
  import { extensionsApi } from '../../extensions/api';
  import { extensions, reloadExtensions } from '../../extensions/extensions.svelte';
  import type { ExtInfo, ExtReplace } from '../../extensions/types';
  import { xt } from '../../extensions/strings';
  import { app } from '../../state.svelte';
  import { errorText } from '../../error-text';

  let { onclose }: { onclose: () => void } = $props();

  let path = $state('');
  let busy = $state(false);
  let error = $state('');
  let granting = $state<string | null>(null);
  let removing = $state<string | null>(null);
  let replacing = $state<ExtReplace | null>(null);
  let clearData = $state(false);
  let changed = $state(false);
  let chose = false;
  let logOf = $state<string | null>(null);
  let logText = $state('');

  const api = () => extensionsApi(app.requireClient());
  const CAPS: Record<string, Parameters<typeof xt>[0]> = { notify: 'cap.notify', 'lines.read': 'cap.lines_read', 'events.read': 'cap.events_read', net: 'cap.net' };
  const capLabel = (c: string) => (CAPS[c] ? xt(CAPS[c]) : c);
  const stateOf = (e: ExtInfo) => (e.error ? 'invalid' : e.enabled ? (e.running ? 'running' : 'idle') : e.needsApproval ? 'needsApproval' : 'off');

  onMount(() => void reloadExtensions(app.requireClient()));

  async function guard(job: () => Promise<unknown>) {
    busy = true;
    error = '';
    try {
      await job();
    } catch (e) {
      error = errorText(e);
    } finally {
      await reloadExtensions(app.requireClient());
      busy = false;
    }
  }

  const install = (over?: ExtReplace) =>
    guard(async () => {
      const from = path.trim();
      replacing = null;
      let e: ExtInfo;
      try {
        e = await (over ? api().install(over.path, { replace: true, id: over.id, keepData: !clearData, shown: over.shown }) : api().install(from));
      } catch (why) {
        const found = (why as { body?: { replaces?: ExtReplace } }).body?.replaces;
        if (!found) throw why;
        chose &&= found.id === over?.id;
        if (!chose) clearData = !found.keepData;
        changed = !!over;
        replacing = found;
        return;
      }
      path = '';
      app.notify(xt('installed', { name: e.name }));
    });

  const enable = ({ id, capabilities }: ExtInfo) =>
    guard(async () => {
      await api().enable(id, capabilities ?? []);
      granting = null;
    });

  const disable = (id: string) => guard(() => api().disable(id));

  const remove = (id: string) =>
    guard(async () => {
      await api().remove(id);
      removing = null;
    });

  async function toggleLog(id: string) {
    if (logOf === id) return void (logOf = null);
    logOf = id;
    logText = '';
    try {
      const text = (await api().log(id)).log;
      if (logOf === id) logText = text;
    } catch (e) {
      if (logOf === id) logText = errorText(e);
    }
  }
</script>

<Modal title={xt('title')} {onclose} width={680}>
  <form
    class="install"
    onsubmit={(e) => {
      e.preventDefault();
      void install();
    }}
  >
    <input class="mono" bind:value={path} oninput={() => (replacing = null)} placeholder={xt('installPath')} aria-label={xt('installPath')} spellcheck="false" />
    <button class="btn primary" type="submit" disabled={busy || !path.trim()}>{xt('install')}</button>
  </form>
  {#if replacing}
    <div class="grant replace" role="group" aria-label={xt('replaceConfirm')}>
      {#if changed}<p role="alert">{xt('replaceChanged')}</p>{/if}
      {#if replacing.installed}
        <strong>{xt('replace', { name: replacing.installed.name, version: replacing.installed.version })}</strong>
        {#if replacing.installed.path}<span class="path">{xt('replaceFrom', { path: replacing.installed.path })}</span>{/if}
        <span class="path">{xt('replaceWith', { name: replacing.name, version: replacing.version, path: replacing.path })}</span>
      {:else}
        <strong>{xt('replaceData', { name: replacing.name, version: replacing.version })}</strong>
      {/if}
      {#if replacing.data}<label><input type="checkbox" bind:checked={clearData} onchange={() => (chose = true)} /> {xt('clearData')}</label>{/if}
      <div class="row">
        <button class="btn primary" disabled={busy} onclick={() => replacing && install(replacing)}>{replacing.installed ? xt('replaceConfirm') : xt('install')}</button>
        <button class="btn" onclick={() => (replacing = null)}>{xt('cancel')}</button>
      </div>
    </div>
  {/if}
  {#if error}<p class="error" role="alert">{error}</p>{/if}

  {#if !extensions.list.length}
    <p class="empty">{#each xt('empty').split('`') as part, i}{#if i % 2}<code>{part}</code>{:else}{part}{/if}{/each}</p>
  {/if}
  <ul>
    {#each extensions.list as e (e.id)}
      <li>
        <div class="head">
          <strong>{e.name}</strong>
          {#if e.version}<span class="faint mono">{e.version}</span>{/if}
          <span class="state {stateOf(e)}">{xt(`state.${stateOf(e)}`)}</span>
        </div>
        {#if e.error}
          <p class="failed">{e.error}</p>
        {:else}
          {#if e.description}<p class="desc">{e.description}</p>{/if}
          <p class="faint">{xt('provides', { commands: e.commands?.length ?? 0, panels: e.panels?.length ?? 0, tools: e.tools?.length ?? 0 })}</p>
          {#if e.runtime}<p class="faint">{xt(`runtime.${e.runtime}`)}</p>{/if}
          {#if e.needsApproval && e.newAccess?.length && granting !== e.id}
            <p>{xt('newAccess')}</p>
            <ul class="caps">{#each e.newAccess as c (c)}<li>{capLabel(c)}</li>{/each}{#if e.events?.length && e.newAccess.some((c) => c.endsWith('.read'))}<li>{xt('listens')} <span class="mono">{e.events.join(', ')}</span></li>{/if}</ul>
          {/if}
        {/if}
        {#if granting === e.id}
          <div class="grant">
            <span>{xt('grant', { name: e.name })}</span>
            <ul class="caps">
              {#each e.capabilities ?? [] as c}<li>{capLabel(c)}</li>{:else}<li>{xt('noCaps')}</li>{/each}
              {#if e.events?.length}<li>{xt('listens')} <span class="mono">{e.events.join(', ')}</span></li>{/if}
            </ul>
            <div class="row">
              <button class="btn primary" disabled={busy} onclick={() => enable(e)}>{xt('confirmEnable')}</button>
              <button class="btn" onclick={() => (granting = null)}>{xt('cancel')}</button>
            </div>
          </div>
        {:else}
          <div class="row">
            {#if !e.error}
              {#if e.enabled}
                <button class="btn" disabled={busy} onclick={() => disable(e.id)}>{xt('disable')}</button>
              {:else}
                <button class="btn primary" disabled={busy} onclick={() => (granting = e.id)}>{xt('enable')}</button>
                {#if e.needsApproval}<button class="btn" disabled={busy} onclick={() => disable(e.id)}>{xt('keepOff')}</button>{/if}
              {/if}
            {/if}
            {#if removing === e.id}
              <button class="btn danger" disabled={busy} onclick={() => remove(e.id)}>{xt('removeConfirm')}</button>
              <button class="btn" onclick={() => (removing = null)}>{xt('cancel')}</button>
            {:else}
              <button class="btn" onclick={() => (removing = e.id)}>{xt('remove')}</button>
            {/if}
            {#if e.log}<button class="btn" aria-expanded={logOf === e.id} onclick={() => toggleLog(e.id)}>{logOf === e.id ? xt('hideLog') : xt('log')}</button>{/if}
          </div>
        {/if}
        {#if logOf === e.id}<pre class="mono log">{logText || xt('logEmpty')}</pre>{/if}
      </li>
    {/each}
  </ul>
</Modal>

<style>
  .install {
    display: flex;
    gap: 8px;
    margin-bottom: 12px;
  }
  .install input {
    flex: 1;
    height: 28px;
    color: var(--text);
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 12px;
  }
  li {
    padding-bottom: 12px;
    border-bottom: 1px solid var(--border);
  }
  .head {
    display: flex;
    align-items: baseline;
    gap: 8px;
  }
  .state {
    margin-left: auto;
    font-size: var(--fs-sm);
    color: var(--text-3);
  }
  .state.running {
    color: var(--accent);
  }
  .state.invalid {
    color: var(--st-failed);
  }
  .state.needsApproval {
    color: var(--attention-ink);
  }
  p {
    margin: 4px 0 0;
    font-size: var(--fs-sm);
  }
  .desc {
    color: var(--text-2);
  }
  .failed,
  .error {
    color: var(--st-failed);
    white-space: pre-wrap;
  }
  .empty {
    padding: 18px 0;
    color: var(--text-3);
    text-align: center;
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    margin-top: 8px;
  }
  .grant {
    margin-top: 8px;
    padding: 8px 12px;
    border-radius: var(--radius);
    background: var(--surface-2);
    font-size: var(--fs-sm);
  }
  .replace {
    display: grid;
    gap: 4px;
    margin: 0 0 12px;
  }
  .replace label {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .path {
    color: var(--text-2);
    overflow-wrap: anywhere;
  }
  .caps {
    margin: 4px 0;
    display: block;
    list-style: disc;
    padding-left: 18px;
    color: var(--text-2);
  }
  .caps li {
    border: 0;
    padding: 0;
  }
  .log {
    margin: 8px 0 0;
    padding: 8px;
    max-height: 200px;
    overflow: auto;
    font-size: var(--fs-sm);
    background: var(--surface-2);
    border-radius: var(--radius);
    white-space: pre-wrap;
    user-select: text;
    -webkit-user-select: text;
  }
</style>
