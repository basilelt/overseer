<script lang="ts">
  import { dropZone } from '../../drop';
  import { onMount } from 'svelte';
  import Paperclip from '@lucide/svelte/icons/paperclip';
  import X from '@lucide/svelte/icons/x';
  import Copy from '@lucide/svelte/icons/copy';
  import ExternalLink from '@lucide/svelte/icons/external-link';
  import CircleCheck from '@lucide/svelte/icons/circle-check';
  import Clapperboard from '@lucide/svelte/icons/clapperboard';
  import Replay from '../record/Replay.svelte';
  import { fileName, formatLog } from '../../record/record';
  import { rt } from '../../record/record.svelte';
  import Modal from '../ui/Modal.svelte';
  import { api } from '../../daemon/api';
  import { feedbackApi } from '../../feedback/feedback-api';
  import { app } from '../../state.svelte';
  import { DaemonError } from '../../daemon/client';
  import { saveSettings, settings } from '../../settings/settings.svelte';
  import { findAgent, taskAgents, isAgentId, DEFAULT_PTY } from '../../agents';
  import { openExternal } from '../../ports/ports.svelte';
  import { diagBackend, fetchServerLog } from '../../diag/diag.svelte';
  import { feedback, type Result } from '../../feedback/feedback.svelte';
  import { ft } from '../../feedback/strings';
  import { triage } from '../../feedback/attach';
  import { DRAFT_ID, feedbackDrafts, initialForm, ownsText } from '../../feedback/draft';
  import { APP_LINES, ATTACH_ACCEPT, VIDEO_FREE_MAX, buildBody, clock, buildDiagnostics, buildPrompt, DEFAULT_REPO, findClone, issueTitle, labelsFor, newIssueUrl, pickSender, SERVER_LINES, validate, wantsDiagnostics, type Kind } from '../../feedback/feedback';
  import { basename } from '../../paths';
  import { errorText } from '../../error-text';
  import { launchDefaults } from '../../settings/launch';
  import { takeFiles } from '../../upload-pipeline';

  const prefill = feedback.prefill;
  const repo = $derived((settings.feedbackRepo ?? '').trim() || DEFAULT_REPO);
  const agentId = $derived(pickSender(app.agents, settings));
  const agent = $derived(findAgent(app.agents, agentId));
  const sendable = $derived(taskAgents(app.agents).filter((a) => a.installed));
  const canAgent = $derived(app.connected && !!agent?.installed && isAgentId(agent.id));
  const host = $derived(app.conn.target.kind === 'local' ? 'local' : app.conn.target.label || app.conn.target.kind);

  const initial = initialForm(prefill, feedbackDrafts.get(DRAFT_ID));
  let kind = $state<Kind>(initial.kind);
  let title = $state(initial.title);
  let description = $state(initial.description);
  let attachments = $state<{ name: string; path: string }[]>([]);
  let includeDiag = $state(!settings.feedbackNoDiagnostics && wantsDiagnostics(initial.kind));
  let investigate = $state(false);
  let showPreview = $state(false);
  let diagText = $state<string | null>(null);
  let busy = $state(false);
  let uploading = $state(0);
  let dropping = $state(false);
  let zone = $state<HTMLElement | null>(null);
  let picker = $state<HTMLInputElement | null>(null);
  let descField = $state<HTMLTextAreaElement | null>(null);
  let recording = $state.raw(prefill?.recording ?? null);
  let recordingPath = $state<string | null>(null);
  let replaying = $state(false);
  let recUploading = $state(false);
  let autoApprove = $state(false);

  const actions = $derived(recording ? { log: formatLog(recording.events), duration: recording.duration } : null);
  const form = $derived({ kind, title, description, attachments: attachments.map((a) => a.path), diagnostics: includeDiag ? diagText : null, actions });
  const body = $derived(buildBody(form));
  const sentBody = $derived(buildBody(form, true));
  const fullTitle = $derived(issueTitle(form));
  const kinds: Kind[] = ['bug', 'idea', 'other'];
  const placeholder = $derived(ft(kind === 'bug' ? 'descriptionBug' : kind === 'idea' ? 'descriptionIdea' : 'descriptionOther'));

  $effect(() => {
    const d = { kind, title, description };
    if (ownsText(prefill) && !feedback.result) feedbackDrafts.set(DRAFT_ID, d);
  });

  async function loadDiagnostics() {
    const client = app.client;
    const [info, version, appTail, server] = await Promise.all([
      diagBackend.info().catch(() => null),
      client && app.connected ? api(client).version().catch(() => null) : Promise.resolve(null),
      prefill?.crash ? Promise.resolve({ lines: prefill.crash.appLog }) : diagBackend.tail(APP_LINES).catch(() => ({ lines: [] as string[] })),
      fetchServerLog(client, app.connected, SERVER_LINES),
    ]);
    diagText = buildDiagnostics({
      appVersion: info?.version ?? '',
      os: info?.os ?? (app.mobile ? 'mobile' : ''),
      arch: info?.arch ?? '',
      serverVersion: version?.version ?? app.conn.version ?? '',
      hostOs: version?.os ?? '',
      hostArch: version?.arch ?? '',
      mode: app.connected ? app.conn.target.kind : 'offline',
      crash: prefill?.crash ? [prefill.crash.summary, prefill.crash.report].filter(Boolean).join('\n\n') : null,
      appLog: appTail.lines,
      serverLog: server.status === 'ok' ? server.tail.lines : [],
      targets: [app.conn.target, ...app.others.map((l) => l.target), ...settings.recentHosts, ...(settings.lastDirect ? [settings.lastDirect] : [])],
      resolved: [app.conn, ...app.others.map((l) => l.conn)].flatMap((c) => c.resolved ?? []),
    });
  }

  function problem(): string | null {
    const p = validate(form, repo);
    if (p === 'description') return ft('needDescription');
    if (p === 'repo') return ft('badRepo');
    if (p === 'tooLong') return ft('tooLong');
    return null;
  }

  function notePlan(name: string, size: number) {
    if (size > VIDEO_FREE_MAX && !/\.(png|jpe?g|gif|webp|svg)$/i.test(name)) app.notify(ft('attachVideoPlan', { name }));
  }

  function reject(message: string) {
    feedback.descError = message;
    descField?.focus();
  }

  async function addFiles(files: File[]) {
    const client = app.client;
    if (!client || !app.connected) return app.notify(ft('offline'), 'error');
    const named = files.map((f) => ({ f, name: f.name || 'screenshot.png', size: f.size }));
    const { ok, refused } = triage(named);
    feedback.refused = refused;
    for (const { f, name } of ok) {
      notePlan(name, f.size);
      uploading++;
      try {
        const local = await client.savePaste(name, new Uint8Array(await f.arrayBuffer()));
        const up = await client.uploadFile(local);
        attachments = [...attachments, { name: up.name, path: up.path }];
      } catch (e) {
        app.notify(ft('failed', { error: `${name}: ${errorText(e)}` }), 'error');
      } finally {
        uploading--;
      }
    }
  }

  async function addPaths(paths: string[]) {
    const client = app.client;
    if (!client || !app.connected) return app.notify(ft('offline'), 'error');
    const { ok, refused } = triage(paths.map((p) => ({ p, name: basename(p), size: 0 })));
    feedback.refused = refused;
    for (const { p } of ok) {
      uploading++;
      try {
        const up = await client.uploadFile(p);
        attachments = [...attachments, { name: up.name, path: up.path }];
      } catch (e) {
        app.notify(ft('failed', { error: `${basename(p)}: ${errorText(e)}` }), 'error');
      } finally {
        uploading--;
      }
    }
  }

  async function attachRecording(r: NonNullable<typeof recording>) {
    if (!r.video) return;
    const client = app.client;
    if (!client || !app.connected) return app.notify(rt('offlineVideo'), 'error');
    const name = fileName(new Date(), r.mime);
    const { ok, refused } = triage([{ name, size: r.video.size }]);
    feedback.refused = refused;
    if (!ok.length) return;
    notePlan(name, r.video.size);
    uploading++;
    recUploading = true;
    try {
      const local = await client.savePaste(name, new Uint8Array(await r.video.arrayBuffer()));
      const up = await client.uploadFile(local);
      if (recording !== r) return;
      recordingPath = up.path;
      attachments = [...attachments, { name: up.name, path: up.path }];
    } catch (e) {
      app.notify(ft('failed', { error: `${name}: ${errorText(e)}` }), 'error');
    } finally {
      uploading--;
      recUploading = false;
    }
  }

  function removeRecording() {
    const path = recordingPath;
    recording = null;
    recordingPath = null;
    replaying = false;
    if (path) attachments = attachments.filter((a) => a.path !== path);
  }

  function removeAttachment(i: number) {
    if (attachments[i]?.path === recordingPath) recordingPath = null;
    attachments = attachments.filter((_, j) => j !== i);
  }

  function onPaste(e: ClipboardEvent) {
    const files = takeFiles(e, e.clipboardData);
    if (files.length) void addFiles(files);
  }

  function onDomDrop(e: DragEvent) {
    dropping = false;
    const files = takeFiles(e, e.dataTransfer);
    if (files.length) void addFiles(files);
  }

  function found(r: Result) {
    feedback.announce(r, (text, kind, action) => app.notify(text, kind, action));
  }

  async function sendWithAgent(id: string = agentId) {
    const p = problem();
    if (p) return reject(p);
    const client = app.client;
    const chosen = findAgent(app.agents, id);
    if (!client || !chosen) return;
    busy = true;
    const here = app.here();
    try {
      const cwd = findClone(app.projects, repo);
      const res = await feedbackApi(client).startFeedback({
        ...launchDefaults(id, app.agents),
        cwd,
        ...DEFAULT_PTY,
        attachments,
        prompt: buildPrompt({ repo, kind, title: fullTitle, attachments: form.attachments, investigate, inClone: !!cwd }),
        body: sentBody,
        ...(autoApprove ? { autoApprove } : {}),
      });
      const term = res.term;
      if (here()) app.followSession(term);
      void feedback.watch(client, term.id, found);
      feedbackDrafts.delete(DRAFT_ID);
      feedback.close();
      app.notify(ft('started', { agent: chosen.name }));
    } catch (e) {
      app.notify(ft('failed', { error: unsupported(e) ?? errorText(e) }), 'error');
    } finally {
      busy = false;
    }
  }

  function sendWithMenu(e: MouseEvent) {
    if (sendable.length < 2) return;
    app.openMenu(
      e,
      ft('sendWith'),
      sendable.map((a) => ({ label: a.name, agent: a.id, default: a.id === agentId, run: () => void sendWithAgent(a.id) })),
    );
  }

  async function sendDirect() {
    const p = problem();
    if (p) return reject(p);
    const client = app.client;
    if (!client) return;
    busy = true;
    try {
      const res = await feedbackApi(client).directFeedback({ repo, title: fullTitle, body: sentBody, labels: labelsFor(kind), attachments });
      feedbackDrafts.delete(DRAFT_ID);
      feedback.showResult({ url: res.url, comment: false });
      if (res.attachWarning) app.notify(ft('attachPartial', { error: res.attachWarning }), 'error');
    } catch (e) {
      app.notify(ft('failed', { error: unsupported(e) ?? errorText(e) }), 'error');
    } finally {
      busy = false;
    }
  }

  function unsupported(e: unknown): string | null {
    return e instanceof DaemonError && (e.status === 404 || e.status === 405) ? ft('tooOld') : null;
  }

  async function openGithub() {
    const p = validate(form, repo);
    if (p === 'description' || p === 'repo') return reject(problem() ?? '');
    let copied = false;
    try {
      await app.client?.copyText(body);
      app.notify(ft('copiedForGithub'));
      copied = true;
    } catch (e) {
      app.notify(errorText(e), 'error');
    }
    await openExternal(newIssueUrl(repo, fullTitle, body, copied)).catch((e) => app.notify(errorText(e), 'error'));
  }

  async function copyLink(url: string) {
    try {
      await app.client?.copyText(url);
      app.notify(ft('linkCopied'));
    } catch (e) {
      app.notify(errorText(e), 'error');
    }
  }

  $effect(() => {
    if (includeDiag && diagText === null && !feedback.result) void loadDiagnostics();
  });

  onMount(() => {
    if (feedback.result) return;
    if (recording) void attachRecording(recording);
    return dropZone({ el: () => zone?.closest('.modal'), rank: 3, hover: (on) => (dropping = on), drop: (paths) => void addPaths(paths) });
  });

  const close = () => feedback.close();
</script>

{#if feedback.result}
  {@const r = feedback.result}
  <Modal title={ft('resultTitle')} onclose={close}>
    <div class="done">
      <CircleCheck size={20} />
      <div>
        <p class="strong">{ft(r.comment ? 'commented' : 'created')}</p>
        <a class="mono link" href={r.url} onclick={(e) => (e.preventDefault(), void openExternal(r.url))}>{r.url}</a>
        <p class="faint small">{ft('resultHint')}</p>
      </div>
    </div>
    {#snippet footer()}
      <button class="btn" onclick={() => copyLink(r.url)}><Copy size={14} />{ft('copyLink')}</button>
      <button class="btn" onclick={() => void openExternal(r.url)}><ExternalLink size={14} />{ft('openLink')}</button>
      <span class="spacer"></span>
      <button class="btn primary" onclick={close}>{ft('done')}</button>
    {/snippet}
  </Modal>
{:else}
  <Modal title={ft('title')} onclose={close} width={600}>
    <div class="sheet" bind:this={zone} onpaste={onPaste} ondragover={(e) => (e.preventDefault(), (dropping = true))} ondragleave={() => (dropping = false)} ondrop={onDomDrop} role="presentation">
      <p class="faint small intro">{ft('intro', { repo })}</p>

      <div class="seg" role="radiogroup" aria-label={ft('kind')}>
        {#each kinds as k (k)}
          <button role="radio" aria-checked={kind === k} class:on={kind === k} onclick={() => ((kind = k), (includeDiag = !settings.feedbackNoDiagnostics && wantsDiagnostics(k)))}>{ft(k)}</button>
        {/each}
      </div>

      <label class="field">
        <span>{ft('titleLabel')}</span>
        <input bind:value={title} placeholder={ft('titleHint')} maxlength="120" />
      </label>

      <label class="field">
        <span>{ft('description')}</span>
        <textarea bind:this={descField} bind:value={description} oninput={() => (feedback.descError = null)} rows="6" {placeholder} spellcheck="true" aria-invalid={feedback.descError ? 'true' : undefined} aria-describedby={feedback.descError ? 'fb-desc-error' : undefined}></textarea>
        {#if feedback.descError}<span class="err" id="fb-desc-error" role="alert">{feedback.descError}</span>{/if}
      </label>

      <div class="field">
        <span>{ft('attachments')}</span>
        <div class="drop" class:on={dropping}>
          <Paperclip size={14} />
          <span class="faint">{ft('attachHint')}</span>
          <button class="linkish" onclick={() => picker?.click()}>{ft('browse')}</button>
          {#if uploading}<span class="faint">· {uploading}…</span>{/if}
          <input bind:this={picker} type="file" multiple hidden accept={ATTACH_ACCEPT} onchange={(e) => (void addFiles(Array.from(e.currentTarget.files ?? [])), (e.currentTarget.value = ''))} />
        </div>
        {#if feedback.refused.length}
          <ul class="err refused" role="alert">
            {#each feedback.refused as m (m)}<li>{m}</li>{/each}
          </ul>
        {/if}
        {#if attachments.length}
          <ul class="files">
            {#each attachments as a, i (a.path)}
              <li>
                <span class="mono">{a.name}</span>
                <button class="icon-btn" aria-label={ft('remove', { name: a.name })} title={ft('remove', { name: a.name })} onclick={() => removeAttachment(i)}><X size={12} /></button>
              </li>
            {/each}
          </ul>
          <p class="faint small">{ft('attachNote')}</p>
        {/if}
      </div>

      {#if recording}
        <div class="field">
          <span>{rt('attached')}</span>
          <div class="rec">
            <Clapperboard size={14} />
            <span class="mono">{clock(recording.duration)}</span>
            <span class="faint">· {rt('actions', { n: recording.events.length })}</span>
            <button class="linkish" aria-expanded={replaying} onclick={() => (replaying = !replaying)}>{rt('replay')}</button>
            {#if recording.video && !recordingPath && !recUploading}
              <button class="linkish" onclick={() => recording && void attachRecording(recording)}>{rt('attachVideo')}</button>
            {/if}
            <span class="spacer"></span>
            <button class="icon-btn" aria-label={rt('discard')} title={rt('discard')} onclick={removeRecording}><X size={12} /></button>
          </div>
          {#if replaying}<Replay {recording} />{/if}
        </div>
      {/if}

      <label class="check">
        <input type="checkbox" class="switch" bind:checked={includeDiag} onchange={() => saveSettings({ feedbackNoDiagnostics: !includeDiag })} />
        <span>{ft('diagnostics')}<small>{ft('diagnosticsHint', { app: APP_LINES, server: SERVER_LINES })}</small></span>
      </label>
      <label class="check">
        <input type="checkbox" class="switch" bind:checked={investigate} disabled={!canAgent} />
        <span>{ft('investigate')}<small>{ft('investigateHint')}</small></span>
      </label>
      <label class="check">
        <input type="checkbox" class="switch" bind:checked={autoApprove} disabled={!canAgent} />
        <span>{ft('autoApprove')}<small>{ft('autoApproveHint')}</small></span>
      </label>

      <button class="linkish preview-toggle" onclick={() => (showPreview = !showPreview)}>{showPreview ? ft('hidePreview') : ft('preview')}</button>
      {#if showPreview}
        <pre class="preview"><strong>{fullTitle}</strong>

{includeDiag && diagText === null ? ft('loading') : body}</pre>
      {/if}

      <p class="faint small">
        {#if !app.connected}{ft('offline')}{:else if canAgent && agent}{ft('via', { agent: agent.name, host })}{:else}{ft('noAgent')}{/if}
      </p>
    </div>

    {#snippet footer()}
      <button class="btn" onclick={openGithub} disabled={busy}><ExternalLink size={14} />{ft('github')}</button>
      {#if app.connected}
        <button class="btn" onclick={sendDirect} disabled={busy || uploading > 0} title={ft('directHint')}>{ft('direct')}</button>
      {/if}
      <span class="spacer"></span>
      <button class="btn" onclick={close}>{ft('cancel')}</button>
      {#if canAgent && agent}
        {#if sendable.length > 1}
          <button class="btn" onclick={sendWithMenu} disabled={busy || uploading > 0 || (includeDiag && diagText === null)} data-tour="feedback-cli" title={ft('sendWithHint')}>{ft('sendWith')}</button>
        {/if}
        <button class="btn primary" onclick={() => void sendWithAgent()} disabled={busy || uploading > 0 || (includeDiag && diagText === null)}>{busy ? ft('sending') : ft('send', { agent: agent.name })}</button>
      {/if}
    {/snippet}
  </Modal>
{/if}

<style>
  .sheet {
    display: grid;
    gap: 12px;
  }
  .intro {
    margin: 0;
  }
  .small {
    font-size: var(--fs-xs);
    margin: 0;
  }
  .field {
    display: grid;
    gap: 4px;
    font-size: var(--fs-sm);
  }
  .field > span {
    color: var(--text-2);
  }
  .field > .err,
  .err {
    color: var(--st-failed);
  }
  .refused {
    margin: 0;
    padding: 0 0 0 16px;
    font-size: var(--fs-xs);
  }
  textarea {
    resize: vertical;
    min-height: 96px;
    font: inherit;
  }
  .seg {
    justify-self: start;
    display: inline-flex;
    padding: 2px;
    gap: 2px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--bg-subtle);
  }
  .seg button {
    padding: 3px 12px;
    border-radius: var(--radius-sm);
    color: var(--text-2);
    font-size: var(--fs-sm);
  }
  .seg button.on {
    background: var(--surface);
    color: var(--text);
    box-shadow: 0 0 0 1px var(--border);
  }
  .drop {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 8px 10px;
    border: 1px dashed var(--border);
    border-radius: var(--radius);
    font-size: var(--fs-sm);
  }
  .drop.on {
    border-color: var(--accent, var(--text-2));
    background: var(--bg-subtle);
  }
  .linkish {
    padding: 0;
    color: var(--text);
    text-decoration: underline;
    font-size: var(--fs-sm);
  }
  .preview-toggle {
    justify-self: start;
    color: var(--text-2);
  }
  .files {
    list-style: none;
    margin: 4px 0 0;
    padding: 0;
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .files li {
    display: inline-flex;
    align-items: center;
    gap: 2px;
    padding: 1px 2px 1px 8px;
    border: 1px solid var(--border);
    border-radius: var(--radius-pill);
    font-size: var(--fs-xs);
  }
  .rec {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 6px 10px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    font-size: var(--fs-sm);
  }
  .check {
    display: flex;
    align-items: flex-start;
    gap: 10px;
    font-size: var(--fs-sm);
  }
  .check span {
    display: grid;
  }
  .check small {
    color: var(--text-3);
    font-size: var(--fs-xs);
  }
  .preview {
    margin: 0;
    max-height: 240px;
    overflow: auto;
    padding: 8px 10px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--bg-subtle);
    font-family: var(--mono);
    font-size: var(--fs-xs);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    user-select: text;
    -webkit-user-select: text;
  }
  .done {
    display: flex;
    gap: 12px;
    align-items: flex-start;
    padding: 4px 0;
    color: var(--text);
  }
  .done :global(svg) {
    color: var(--st-input);
    flex: none;
    margin-top: 2px;
  }
  .done p {
    margin: 0 0 4px;
  }
  .strong {
    font-weight: 600;
  }
  .link {
    display: block;
    font-size: var(--fs-sm);
    overflow-wrap: anywhere;
    margin-bottom: 6px;
  }
  .mono {
    font-family: var(--mono);
  }
  .spacer {
    flex: 1;
  }
</style>
