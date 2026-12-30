import { describe, expect, it } from 'vitest';
import { readFileSync } from 'node:fs';

const rule = (sel: string) => {
  const src = readFileSync(new URL('./AcpDialog.svelte', import.meta.url), 'utf8');
  const at = src.indexOf(`  ${sel} {`);
  return at < 0 ? '' : src.slice(at, src.indexOf('}', at));
};

describe('agent picker rows', () => {
  it('keeps the name and the Not installed tag on one line, so a narrow phone truncates the hint instead', () => {
    expect(rule('.tag')).toContain('white-space: nowrap');
    expect(rule('.tag')).toContain('flex: none');
    expect(rule('.hint')).toContain('text-overflow: ellipsis');
  });
});
