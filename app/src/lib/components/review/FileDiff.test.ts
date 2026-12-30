import { describe, expect, it } from 'vitest';
import { render } from 'svelte/server';
import type { ReviewStore } from '../../review/store.svelte';
import type { ReviewFile } from '../../review/types';
import FileDiff from './FileDiff.svelte';

const file: ReviewFile = { path: 'run.sh', oldPath: 'run.sh', status: 'modified', binary: false, additions: 0, deletions: 0, hash: 'h', viewed: false, truncated: false, hunks: [] };
const store = { expanded: new Map(), fileLines: new Map(), mode: 'unified', threads: [], draft: null, unfolded: new Map(), collapsed: new Map(), isCollapsed: () => false } as unknown as ReviewStore;
const html = (modes?: ReviewFile['modes']) => render(FileDiff, { props: { store, file: { ...file, modes } } }).body;

describe('FileDiff file kind', () => {
  it('says when a file became executable or a symbolic link', () => {
    expect(html({ from: '100644', to: '100755' })).toContain('Regular file → Executable file');
    expect(html({ from: '100644', to: '120000' })).toContain('Regular file → Symbolic link');
  });

  it('says nothing when the kind did not change', () => {
    expect(html()).not.toContain('Regular file');
  });
});
