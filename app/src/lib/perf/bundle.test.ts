import { describe, expect, it, vi } from 'vitest';
import { build, type Rolldown } from 'vite';

const ENTRY_BUDGET_KB = 340;
const STARTUP_BUDGET_KB = 530;
const LAZY_ONLY = [
  'hljs',
  'hljs-core',
  'mock',
  'ReviewView',
  'ReviewTab',
  'KanbanView',
  'StatesView',
  'ProfileSelect',
  'ConnBanner',
  'ChatView',
  'MobileShell',
  'MobileConnect',
  'SettingsDialog',
  'ExtensionsDialog',
  'ExtensionPanel',
  'GraphTabKind',
  'ProfilesDialog',
  'CommandPalette',
  'NewSessionList',
  'Menu',
  'DemoPill',
  'HostMenu',
  'UpdateDialog',
  'ApkUpdateSheet',
  'ApkUpdateHost',
  'apk-update\.svelte',
  'SidePanel',
  'UsageChip',
  'SystemChip',
  'os-send',
  'termrender',
  'VoicePill',
  'voice\.svelte',
];

async function chunks(): Promise<Rolldown.OutputChunk[]> {
  const out = await build({ configFile: 'vite.config.ts', mode: 'production', logLevel: 'silent', build: { write: false, reportCompressedSize: false } });
  const result = (Array.isArray(out) ? out[0] : out) as Rolldown.RolldownOutput;
  return result.output.filter((o): o is Rolldown.OutputChunk => o.type === 'chunk');
}

describe('production bundle budget', () => {
  it('keeps the startup JS small and heavy views lazy', { timeout: 120_000 }, async () => {
    const all = await chunks();
    const byFile = new Map(all.map((c) => [c.fileName, c]));
    const entry = all.find((c) => c.isEntry)!;
    const startup = new Set<string>();
    const visit = (c: Rolldown.OutputChunk) => {
      if (startup.has(c.fileName)) return;
      startup.add(c.fileName);
      for (const f of c.imports) visit(byFile.get(f)!);
    };
    visit(entry);
    const kb = (c: Rolldown.OutputChunk) => c.code.length / 1024;
    const total = [...startup].reduce((s, f) => s + kb(byFile.get(f)!), 0);
    expect(kb(entry)).toBeLessThan(ENTRY_BUDGET_KB);
    expect(total).toBeLessThan(STARTUP_BUDGET_KB);
    expect(LAZY_ONLY.filter((n) => !all.some((c) => c.name === n))).toEqual([]);
    expect([...startup].map((f) => byFile.get(f)!.name).filter((n) => LAZY_ONLY.includes(n))).toEqual([]);
    const startupIds = [...startup].flatMap((f) => byFile.get(f)!.moduleIds);
    const allIds = all.flatMap((c) => c.moduleIds);
    for (const lazyModule of [/\/i18n\/(?!en\.ts)[^/]+\.ts$/, /\/i18n\/parts\/(tour|settings|ext|review|mobile|dialogs)(\.use)?\.ts$/, /\/feedback\/strings\.ts$/, /\/lib\/feedback\/feedback\.ts$/, /\/review\/threads\.ts$/, /\/tour\/steps\.ts$/]) {
      expect(allIds.some((m) => lazyModule.test(m)), `${lazyModule} matches a module of the build`).toBe(true);
      expect(startupIds.filter((m) => lazyModule.test(m))).toEqual([]);
    }
    expect(all.filter((c) => !startup.has(c.fileName)).some((c) => c.moduleIds.some((m) => m.endsWith('/i18n/fr.ts')))).toBe(true);
  });

  it('ships each lazy dictionary with the views that read it, without a second round trip', { timeout: 120_000 }, async () => {
    const all = await chunks();
    const byFile = new Map(all.map((c) => [c.fileName, c]));
    const statics = (c: Rolldown.OutputChunk, seen = new Set<string>()): string[] => {
      if (seen.has(c.fileName)) return [];
      seen.add(c.fileName);
      return [...c.moduleIds, ...c.imports.flatMap((f) => statics(byFile.get(f)!, seen))];
    };
    for (const [view, part] of [['ReviewView', 'review'], ['MobileShell', 'mobile'], ['SettingsDialog', 'dialogs'], ['ConnBanner', 'dialogs']]) {
      const chunk = all.find((c) => c.name === view);
      expect(chunk, view).toBeDefined();
      expect(statics(chunk!).some((m) => m.endsWith(`/i18n/parts/${part}.ts`)), `${view} loads ${part}`).toBe(true);
    }
  });
});

describe('APK updater only in the builds that update themselves', () => {
  const updater = (all: Rolldown.OutputChunk[]) => all.flatMap((c) => Object.entries(c.modules)).filter(([id, m]) => /\/mobile\/(apk-update\.svelte\.ts|ApkUpdate\w+\.svelte)$/.test(id) && m.renderedLength > 0).map(([id]) => id);
  const commands = (all: Rolldown.OutputChunk[]) => all.filter((c) => c.code.includes('apk_update_check'));

  it('ships it in the GitHub build', { timeout: 120_000 }, async () => {
    const all = await chunks();
    expect(updater(all).length).toBeGreaterThan(0);
    expect(commands(all).length).toBeGreaterThan(0);
  });

  it.each([
    ['Google Play', { OVERSEER_DISTRIBUTION: 'play', TAURI_ENV_PLATFORM: 'android' }],
    ['iOS', { TAURI_ENV_PLATFORM: 'ios' }],
  ])('leaves it out of the %s build', { timeout: 120_000 }, async (_, env) => {
    for (const [k, v] of Object.entries(env)) vi.stubEnv(k, v);
    const all = await chunks();
    expect(updater(all)).toEqual([]);
    expect(commands(all)).toEqual([]);
  });
});
