import type { UiNode } from './types';

export const NODE_TYPES = ['stack', 'row', 'heading', 'text', 'code', 'badge', 'list', 'table', 'button', 'input', 'progress', 'link'] as const;

const MAX_DEPTH = 12;
const MAX_NODES = 2000;

export function str(v: unknown): string {
  return typeof v === 'string' ? v : v == null ? '' : String(v);
}

export function safeUrl(v: unknown): string | null {
  const s = str(v);
  return /^https?:\/\//i.test(s) ? s : null;
}

export function clean(root: unknown): UiNode | null {
  let nodes = 0;
  const walk = (n: unknown, depth: number): UiNode | null => {
    if (!n || typeof n !== 'object' || depth > MAX_DEPTH || ++nodes > MAX_NODES) return null;
    const node = n as UiNode;
    if (!(NODE_TYPES as readonly string[]).includes(node.type)) return null;
    if (node.type === 'link' && !safeUrl(node.url)) return null;
    const kids = Array.isArray(node.children) ? node.children.map((c) => walk(c, depth + 1)).filter((c): c is UiNode => !!c) : undefined;
    return kids ? { ...node, children: kids } : node;
  };
  return walk(root, 0);
}

export function inputsOf(root: UiNode | null): Record<string, string> {
  const out: Record<string, string> = {};
  const walk = (n: UiNode) => {
    if (n.type === 'input' && typeof n.name === 'string') out[n.name] = str(n.value);
    n.children?.forEach(walk);
  };
  if (root) walk(root);
  return out;
}

export function progressOf(v: unknown): number {
  const n = typeof v === 'number' ? v : Number(v);
  return Number.isFinite(n) ? Math.min(1, Math.max(0, n)) : 0;
}

export function panelKey(ext: string, panel: string): string {
  return `${ext}/${panel}`;
}

export function parsePanelKey(arg: string | null): { ext: string; panel: string } | null {
  const [ext, panel, ...rest] = (arg ?? '').split('/');
  return ext && panel && !rest.length ? { ext, panel } : null;
}
