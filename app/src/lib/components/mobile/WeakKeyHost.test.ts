import { afterEach, describe, expect, it } from 'vitest';
import { render } from 'svelte/server';
import WeakKeyHost from './WeakKeyHost.svelte';
import { weakKey } from '../../mobile/weak-key.svelte';

afterEach(() => weakKey.reset());

const body = () => render(WeakKeyHost, { props: {} }).body;

describe('WeakKeyHost', () => {
  it('renders nothing while the prompt is closed', () => {
    expect(body()).not.toContain('dialog');
  });

  it('shows the dialog with the key type and both buttons when open', () => {
    weakKey.open = true;
    weakKey.kind = 'ed25519';
    const out = body();
    expect(out).toContain('role="dialog"');
    expect(out).toContain("Update this phone's SSH key");
    expect(out).toContain("this phone's key is Ed25519");
    expect(out).toContain('NSA advisory');
    expect(out).toContain('>Change key<');
    expect(out).toContain('>Not now<');
  });
});
