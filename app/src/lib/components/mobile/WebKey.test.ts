import { describe, expect, it } from 'vitest';
import { render } from 'svelte/server';
import WebKey from './WebKey.svelte';
import src from './WebKey.svelte?raw';
import { WebKeyModel } from '../../web/web-key.svelte';
import { declOf } from '../../../test/css';
import type { DeviceKey } from '../../types';

const key: DeviceKey = { publicKey: 'ssh-ed25519 AAAAC3 overseer-web', fingerprint: 'SHA256:abc', installCommand: 'echo AAAAC3 >> ~/.ssh/authorized_keys', kind: 'ed25519', weak: false, keys: [], previous: [], hosts: [] };

function html(setup: (m: WebKeyModel) => void = () => {}): string {
  const model = new WebKeyModel(() => null, () => '');
  setup(model);
  let out = render(WebKey, { props: { model } }).body;
  for (let prev = ''; prev !== out; ) {
    prev = out;
    out = out.replace(/<!--[\s\S]*?--!?>/g, '');
  }
  return out;
}

describe('WebKey', () => {
  it('says the private key never leaves the browser and shows a loading line first', () => {
    const out = html();
    expect(out).toContain('never leaves it');
    expect(out).toContain('Creating the device key');
  });

  it('shows the fingerprint, the public key and the install actions', () => {
    const out = html((m) => (m.key = key));
    expect(out).toContain('SHA256:abc');
    expect(out).toContain('ssh-ed25519 AAAAC3 overseer-web');
    expect(out).toContain('Copy the install command');
    expect(out).not.toContain('Creating the device key');
  });

  it('offers a new key and an import, with the textarea hidden until asked', () => {
    const closed = html((m) => (m.key = key));
    expect(closed).toContain('Create a new key');
    expect(closed).toContain('Import a key');
    expect(closed).not.toContain('<textarea');
    const open = html((m) => ((m.key = key), (m.importing = true)));
    expect(open).toContain('<textarea');
    expect(open).toContain('Import key');
  });

  it('asks for confirmation before replacing the key', () => {
    expect(html((m) => (m.armed = true))).toContain('Replace the key of this browser?');
  });

  it('shows a load error outside the import form and the import error inside it, once', () => {
    const load = html((m) => (m.error = 'IndexedDB blocked'));
    expect(load).toContain('role="alert"');
    expect(load).toContain('IndexedDB blocked');
    const imp = html((m) => ((m.importing = true), (m.error = 'not an OpenSSH key')));
    expect(imp.match(/not an OpenSSH key/g)).toHaveLength(1);
  });

  it('disables the import button until something is pasted', () => {
    expect(html((m) => (m.importing = true))).toMatch(/<button[^>]*disabled[^>]*>Import key/);
    expect(html((m) => ((m.importing = true), (m.pem = 'x')))).not.toMatch(/<button[^>]*disabled[^>]*>Import key/);
  });

  it('CSS guard: buttons are touch sized and the error uses a status token', () => {
    expect(declOf(src, '.actions .btn', 'min-height')).toBe('44px');
    expect(declOf(src, '.error', 'color')).toBe('var(--st-failed)');
  });
});
