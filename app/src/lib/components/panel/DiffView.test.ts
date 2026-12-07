import { describe, expect, it } from 'vitest';
import { render } from 'svelte/server';
import DiffView from './DiffView.svelte';

const diff = (path: string) => `diff --git a/${path} b/${path}\nnew file mode 100644\n--- /dev/null\n+++ b/${path}\n@@ -0,0 +1 @@\n+x\n`;

describe('DiffView file header', () => {
  it.each(['.gitmodules', '40_code/lib', 'src/a.ts'])('keeps %s in reading order inside the right-to-left ellipsis box', (path) => {
    const html = render(DiffView, { props: { diff: diff(path) } }).body;
    expect(html).toContain(`<bdi dir="ltr">${path}</bdi>`);
  });
});
