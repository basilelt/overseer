export type Category = 'color' | 'font-size' | 'radius';

export const CATEGORIES: Category[] = ['color', 'font-size', 'radius'];

export type Counts = Record<Category, number>;

const COLOR = /#[0-9a-fA-F]{3,8}\b|\b(?:rgba?|hsla?|oklch|oklab)\(/g;
const FONT_SIZE = /font-size:\s*[0-9.]+(?:px|rem|em)/g;
const RADIUS = /border-radius:\s*[0-9.]+px/g;

export function styleText(file: string, source: string): string {
  if (file.endsWith('.css')) return source;
  const blocks = source.match(/<style[^>]*>[\s\S]*?<\/style>/g) ?? [];
  return blocks.join('\n');
}

function stripComments(text: string): string {
  return text.replace(/\/\*[\s\S]*?\*\//g, '');
}

export function countViolations(file: string, source: string): Counts {
  const text = stripComments(styleText(file, source));
  const n = (re: RegExp) => (text.match(re) ?? []).length;
  return { color: n(COLOR), 'font-size': n(FONT_SIZE), radius: n(RADIUS) };
}

export const EXEMPT = [/^app\.css$/, /^lib\/theme\//, /^lib\/design\//];

export function isExempt(rel: string): boolean {
  return EXEMPT.some((re) => re.test(rel));
}

export type Baseline = Record<string, Partial<Counts>>;

export function overBudget(rel: string, counts: Counts, baseline: Baseline): string[] {
  const allowed = baseline[rel] ?? {};
  return CATEGORIES.filter((c) => counts[c] > (allowed[c] ?? 0)).map(
    (c) => `${rel}: ${counts[c]} raw ${c} value(s), ${allowed[c] ?? 0} allowed; use the tokens in app.css (see DESIGN.md)`,
  );
}

export function nextBaseline(files: Record<string, Counts>): Baseline {
  const out: Baseline = {};
  for (const rel of Object.keys(files).sort()) {
    const entry: Partial<Counts> = {};
    for (const c of CATEGORIES) if (files[rel][c] > 0) entry[c] = files[rel][c];
    if (Object.keys(entry).length) out[rel] = entry;
  }
  return out;
}
