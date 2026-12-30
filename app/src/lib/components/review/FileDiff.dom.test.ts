import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import { ReviewStore } from '../../review/store.svelte';
import type { ReviewFile } from '../../review/types';
import FileDiff from './FileDiff.svelte';
import FileTree from './FileTree.svelte';

const file = (path: string, text: string): ReviewFile =>
  ({
    path,
    oldPath: path,
    status: 'modified',
    additions: 1,
    deletions: 0,
    hash: 'h',
    viewed: false,
    binary: false,
    truncated: false,
    hunks: [{ oldStart: 1, oldLines: 0, newStart: 1, newLines: 1, header: '', lines: [{ kind: 'add', new: 1, text }] }],
  }) as unknown as ReviewFile;

let shown: Record<string, unknown>[] = [];
beforeEach(() => void vi.stubGlobal('IntersectionObserver', undefined));
afterEach(() => {
  vi.unstubAllGlobals();
  for (const c of shown) unmount(c);
  shown = [];
  document.body.innerHTML = '';
});

describe('a file of the diff', () => {
  it.each(['constructor', '__proto__', 'toString'])('folds, unfolds and expands a file named %s', (path) => {
    const store = new ReviewStore({ worktree: '/w' });
    shown.push(mount(FileDiff, { target: document.body, props: { store, file: file(path, 'one') } }));
    flushSync();
    const toggle = document.querySelector<HTMLButtonElement>('.fhead .chev')!;
    expect(document.querySelector('.grid')).not.toBeNull();
    toggle.click();
    flushSync();
    expect(store.isCollapsed(path)).toBe(true);
    expect(document.querySelector('.grid')).toBeNull();
    toggle.click();
    flushSync();
    expect(document.querySelector('.grid')).not.toBeNull();
    store.unfold(path, 2);
    expect(store.unfolded.get(path)).toEqual([2]);
  });

  it('marks characters that hide or reorder text, in the code and in the name', () => {
    const store = new ReviewStore({ worktree: '/w' });
    shown.push(mount(FileDiff, { target: document.body, props: { store, file: file('a\u202etxt.sh', 'if (<admin>\u202e) {') } }));
    flushSync();
    expect(document.querySelector('.path')!.textContent).toContain('a\\u202etxt.sh');
    const code = document.querySelector('.code')!;
    expect(code.textContent).toBe('if (<admin>\\u202e) {');
    expect(code.querySelector('.unseen')!.textContent).toBe('\\u202e');
  });

  it('folds a folder named like an object member in the file tree', () => {
    const files = [file('__proto__/a.ts', 'x'), file('src/b.ts', 'x')];
    shown.push(mount(FileTree, { target: document.body, props: { files, counts: new Map([['src/b.ts', 3]]), selected: null, onselect: () => {} } }));
    flushSync();
    const dir = [...document.querySelectorAll<HTMLButtonElement>('.dir')].find((b) => b.textContent!.includes('__proto__'))!;
    expect(document.body.textContent).toContain('a.ts');
    dir.click();
    flushSync();
    expect(document.body.textContent).not.toContain('a.ts');
    expect(document.querySelector('.cc')!.textContent).toBe('3');
  });
});
