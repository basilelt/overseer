import { pickAgent } from '../agents';
import type { AgentInfo, HostTarget, Project } from '../types';
import { redact, withoutProxyCommand } from './redact';

export * from './feedback-watch';
export { redact };

export const DEFAULT_REPO = 'basilelt/overseer';
export const PRIVACY_URL = `https://github.com/${DEFAULT_REPO}/blob/main/PRIVACY.md`;
export const REPORT = '@REPORT@';
export const ATTACHMENTS = '@ATTACHMENTS@';
export const IMAGE_EXTS = ['png', 'jpg', 'jpeg', 'gif', 'webp', 'svg'];
export const VIDEO_EXTS = ['mp4', 'mov', 'webm'];
export const ATTACH_ACCEPT = [...IMAGE_EXTS, ...VIDEO_EXTS].map((e) => `.${e}`).join(',');
export const IMAGE_MAX = 10 * 1024 * 1024;
export const VIDEO_MAX = 100 * 1024 * 1024;
export const VIDEO_FREE_MAX = 10 * 1024 * 1024;
export const APP_LINES = 200;
export const SERVER_LINES = 100;
export const MAX_BODY = 60_000;
const MAX_URL_BODY = 6_000;

export type Kind = 'bug' | 'idea' | 'other';

export const KIND_PREFIX: Record<Kind, string> = { bug: 'Bug', idea: 'Idea', other: 'Feedback' };
export const KIND_LABEL: Record<Kind, string> = { bug: 'bug', idea: 'enhancement', other: 'feedback' };

export interface Form {
  kind: Kind;
  title: string;
  description: string;
  attachments: string[];
  diagnostics: string | null;
  actions?: { log: string; duration: number } | null;
}

export type Problem = 'description' | 'repo' | 'tooLong';

export type AttachProblem = 'type' | 'image' | 'video';

export function attachProblem(name: string, size = 0): AttachProblem | null {
  const ext = /\.([A-Za-z0-9]{1,10})$/.exec(name)?.[1]?.toLowerCase() ?? '';
  if (IMAGE_EXTS.includes(ext)) return size > IMAGE_MAX ? 'image' : null;
  if (VIDEO_EXTS.includes(ext)) return size > VIDEO_MAX ? 'video' : null;
  return 'type';
}

export function validRepo(repo: string): boolean {
  return /^(?![-.])[A-Za-z0-9_.-]+\/(?![-.])[A-Za-z0-9_.-]+$/.test(repo.trim());
}

export function validate(f: Form, repo: string): Problem | null {
  if (!f.description.trim()) return 'description';
  if (!validRepo(repo)) return 'repo';
  if (buildBody(f).length > MAX_BODY) return 'tooLong';
  return null;
}

export function issueTitle(f: Pick<Form, 'kind' | 'title' | 'description'>): string {
  const own = redact(f.title.trim() || f.description.trim().split('\n')[0].trim());
  const short = own.length > 80 ? `${own.slice(0, 79).trimEnd()}…` : own;
  return `${KIND_PREFIX[f.kind]}: ${short}`;
}

export function wantsDiagnostics(kind: Kind): boolean {
  return kind !== 'idea';
}

export function labelsFor(kind: Kind): string[] {
  return kind === 'other' ? ['feedback'] : [KIND_LABEL[kind], 'feedback'];
}

const COMMON_NAMES = new Set(['local', 'localhost', 'root', 'git', 'as', 'ssh', 'none', 'app', 'server', 'host', 'user', 'address', 'home', 'log', 'conn', 'info', 'warn', 'error']);
const LOOPBACK = /^(?:127\.|0\.0\.0\.0$|::1?$)/;

const ENDPOINT = /(\[[^\]\s]{1,64}\]|[^\s()[\]]+):\d+(?: as ([^\s,)]+))?/y;
const BARE_IPV6 = /(?<![\w:.])(?=[0-9a-f:]{0,39}::|(?:[0-9a-f]{1,4}:){7})[0-9a-f:]{2,39}(?:%\w{1,16})?(?![\w:])/gi;
const isIpv6 = (s: string): boolean => /\d/.test(s) && s.split('::').length < 3;

function wordBefore(s: string, end: number, word: RegExp): string {
  let i = end;
  while (i > 0 && end - i < 255 && word.test(s[i - 1])) i--;
  return s.slice(i, end);
}

/** Replaces the hosts, users and addresses of the user's machines with labels. */
export function hideMachines(text: string, targets: Pick<HostTarget, 'kind' | 'host' | 'label'>[] = [], resolved: string[] = []): string {
  const labels = new Map<string, string>();
  const count = { host: 0, user: 0, address: 0 };
  const add = (kind: keyof typeof count, raw: string | undefined) => {
    const name = (raw ?? '').trim().replace(/^\[|\]$/g, '').toLowerCase();
    if (name.length < 2 || COMMON_NAMES.has(name) || LOOPBACK.test(name) || labels.has(name)) return;
    labels.set(name, `${kind}-${++count[kind]}`);
  };
  const destination = (s: string) => {
    const m = /^(?:([^@]+)@)?(\[[^\]]+\]|[^:]+)(?::\d+)?$/.exec(s.replace(/^ssh:\/\//, ''));
    add('host', m?.[2] ?? s);
    add('user', m?.[1]);
  };
  for (const h of targets) {
    if (h.kind === 'local') continue;
    if (h.kind === 'ssh' && h.host) destination(h.host);
    if (h.label) destination(h.label);
  }
  const clean = withoutProxyCommand(text);
  const known = withoutProxyCommand(`${clean}\n${resolved.join('\n')}`);
  const endpoint = (alias: string, at: number) => {
    ENDPOINT.lastIndex = at;
    const m = ENDPOINT.exec(known);
    if (!m) return;
    destination(alias);
    add('address', m[1]);
    add('user', m[2]);
  };
  for (const m of known.matchAll(/ → /g)) {
    ENDPOINT.lastIndex = m.index + 3;
    const named = ENDPOINT.exec(known);
    if (named && (named[2] || known.startsWith(' via Proxy', ENDPOINT.lastIndex))) endpoint(wordBefore(known, m.index, /[^\s()]/), m.index + 3);
  }
  for (const m of known.matchAll(/ via ProxyJump ([^,\n]+)/g)) {
    let at = m.index + ' via ProxyJump '.length;
    for (const hop of m[1].split(' → ')) {
      const alias = hop.trim().split(' ')[0];
      if (hop[alias.length + 1] === '(') endpoint(alias, at + alias.length + 2);
      else destination(alias);
      at += hop.length + 3;
    }
  }
  for (const m of known.matchAll(/@(\[[^\]\s]{1,64}\]|(?=[0-9a-f:]{0,39}::|(?:[0-9a-f]{1,4}:){7})[0-9a-f:]{2,39}(?:%\w{1,16})?|[\w.-]+)(:\d+\b|: Permission denied)/gi)) {
    const user = wordBefore(known, m.index, /[\w.-]/);
    if (!user) continue;
    add('user', user);
    add(m[2].startsWith(': ') ? 'host' : 'address', m[1]);
  }
  for (const m of known.matchAll(/(?:connect to (?:host|address)|closed by|reset by|timed out with) (\S{1,255}) port \d/g)) add('address', m[1]);
  for (const m of known.matchAll(/\\Users\\+([^.\\/:"'\r\n][^\\/:"'\r\n]{0,63})(?=\\)/g)) add('user', m[1]);
  for (const m of known.matchAll(/(?:\/home|[\\/]Users)[\\/]+([^.\\/\s:"'][^\\/\s:"']*)/g)) add('user', m[1]);
  for (const m of known.matchAll(/(?<![\w.])(?:\d{1,3}\.){3}\d{1,3}(?![\w.]*\w)/g)) add('address', m[0]);
  for (const m of known.matchAll(/\[([0-9a-f]*:[0-9a-f:.]+(?:%\w+)?)\]/gi)) add('address', m[1]);
  for (const m of known.matchAll(BARE_IPV6)) if (isIpv6(m[0]) && !labels.has(m[0].replace(/:\d+$/, '').toLowerCase())) add('address', m[0]);
  if (!labels.size) return clean;
  const names = [...labels.keys()].sort((a, b) => b.length - a.length).map((n) => n.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'));
  return clean.replace(new RegExp(`(?<![A-Za-z0-9_-])(?:${names.join('|')})(?![A-Za-z0-9_-])`, 'gi'), (m) => labels.get(m.toLowerCase()) ?? m);
}

export interface DiagInput {
  appVersion: string;
  os: string;
  arch: string;
  serverVersion: string;
  hostOs: string;
  hostArch: string;
  mode: string;
  crash?: string | null;
  appLog: string[];
  serverLog: string[];
  targets?: Pick<HostTarget, 'kind' | 'host' | 'label'>[];
  resolved?: string[];
}

export function buildDiagnostics(d: DiagInput): string {
  const head = [
    `App: ${d.appVersion || '?'} (${[d.os, d.arch].filter(Boolean).join(' ') || '?'})`,
    `Server: ${d.serverVersion || '?'} (${[d.hostOs, d.hostArch].filter(Boolean).join(' ') || '?'})`,
    `Connection: ${d.mode || '?'}`,
  ];
  const parts: string[] = [];
  if (d.crash) parts.push(`--- Crash report ---\n${d.crash.trimEnd()}`);
  parts.push(`--- App log (last ${Math.min(d.appLog.length, APP_LINES)} lines) ---\n${d.appLog.slice(-APP_LINES).join('\n') || '(empty)'}`);
  parts.push(`--- Server log (last ${Math.min(d.serverLog.length, SERVER_LINES)} lines) ---\n${d.serverLog.slice(-SERVER_LINES).join('\n') || '(empty)'}`);
  return redact(`${head.join('\n')}\n\n${hideMachines(parts.join('\n\n'), d.targets, d.resolved)}`);
}

export function clock(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
}

function fence(text: string): string {
  const longest = Math.max(2, ...Array.from(text.matchAll(/`+/g), (m) => m[0].length));
  const f = '`'.repeat(longest + 1);
  return `${f}text\n${text}\n${f}`;
}

export function buildBody(f: Form, upload = false): string {
  const out = [`**Type:** ${KIND_PREFIX[f.kind]}`, '', f.description.trim()];
  if (f.attachments.length) out.push('', '### Attachments', ...(upload ? [ATTACHMENTS] : f.attachments.map((p) => `- \`${p}\``)));
  if (f.actions?.log) out.push('', `<details><summary>Recorded actions (${clock(f.actions.duration)})</summary>`, '', fence(f.actions.log), '', '</details>');
  if (f.diagnostics) out.push('', '<details><summary>Diagnostics</summary>', '', fence(f.diagnostics), '', '</details>');
  out.push('', '_Sent from Overseer._');
  return redact(out.join('\n')) + '\n';
}

export interface PromptInput {
  repo: string;
  kind: Kind;
  title: string;
  attachments: string[];
  investigate: boolean;
  inClone: boolean;
}

export function buildPrompt(p: PromptInput): string {
  const label = labelsFor(p.kind);
  const lines = [
    `File one piece of Overseer user feedback as a GitHub issue in ${p.repo}, on behalf of the user. Use their own \`gh\` login; never print or ask for tokens.`,
    '',
    `The user's report (Markdown, already redacted) is in ${REPORT}. Read it first.`,
    `Suggested title: ${p.title}`,
    '',
    '1. Run `gh auth status`. If gh is missing or not logged in, stop and tell the user to run `gh auth login`.',
    `2. Look for duplicates: \`gh issue list --repo ${p.repo} --state all --search "<keywords>" --limit 20\`. If an open issue already describes the same thing, add the report as a comment with \`gh issue comment <number> --repo ${p.repo} --body-file <file>\` instead of creating a new issue.`,
    `3. Otherwise create exactly ONE issue with \`gh issue create --repo ${p.repo} --title "<title>" --body-file <file>\`:`,
    `   - Title starts with "${KIND_PREFIX[p.kind]}: ", short and specific.`,
    "   - Body: keep the user's words (fix only typos and formatting).",
  ];
  if (p.kind === 'bug') lines.push('   - Add "Steps to reproduce", "Expected" and "Actual" sections from the report; write "Not specified" when the report does not say. Do not invent details.');
  lines.push(
    '   - Keep the <details> Diagnostics and Recorded actions blocks exactly as they are in the report. The times in Recorded actions match the attached recording.',
    `   - Labels: ${label.map((l) => `\`${l}\``).join(', ')}. Check \`gh label list --repo ${p.repo}\`; create a missing label with \`gh label create\` only if you have permission. If labels fail, create the issue without them.`,
    '   - Write the final body to a new file from `mktemp`, never inside a repository.',
  );
  if (p.attachments.length)
    lines.push(
      `   - Attachments (local files): ${p.attachments.join(', ')}. Pass each one with \`--attach <path>\` on the \`gh issue create\` (or \`gh issue comment\`) command; gh uploads it to the issue. Check \`gh issue create --help\` lists \`--attach\`; if gh is too old (needs 2.99+), keep the "Attachments" list of paths from the report and tell the user to update gh or drag the files into the issue. If gh refuses a file, keep it listed under "Attachments" with the reason. Once attached, replace that list in the body with "Attached below."`,
    );
  if (p.investigate)
    lines.push(
      `4. Before filing, investigate read-only: read the diagnostics, then search ${p.inClone ? 'the code in this checkout' : 'the logs in ~/.overseer'} for the likely cause, and add a short "Likely cause" section with file paths. Read only.`,
    );
  lines.push(
    '',
    'Do not edit, create or delete files in any repository, and do not commit or push.',
    'When done, print the URL of the new issue (or of your comment) as the very last line, exactly in this form: ISSUE_URL=<url>',
  );
  return lines.join('\n');
}

export function repoSlug(remote: string | undefined): string | null {
  if (!remote) return null;
  const m = /github\.com[:/]+([^/\s]+)\/([^/\s]+?)(?:\.git)?\/?$/i.exec(remote.trim());
  return m ? `${m[1]}/${m[2]}`.toLowerCase() : null;
}

export function findClone(projects: Project[], repo: string): string | undefined {
  const want = repo.trim().toLowerCase();
  return projects.find((p) => !p.missing && repoSlug(p.repo) === want)?.path;
}

export interface SenderPrefs {
  feedbackAgent?: string;
  defaultAgent: string;
}

export function pickSender(agents: AgentInfo[], prefs: SenderPrefs): string {
  return pickAgent(agents, prefs.feedbackAgent ?? prefs.defaultAgent);
}

export function newIssueUrl(repo: string, title: string, body: string, copied = true): string {
  const b = body.length > MAX_URL_BODY ? `${body.slice(0, MAX_URL_BODY)}\n\n(truncated${copied ? ': the full report was copied to the clipboard' : ''})` : body;
  return `https://github.com/${repo}/issues/new?title=${encodeURIComponent(title)}&body=${encodeURIComponent(b)}`;
}
