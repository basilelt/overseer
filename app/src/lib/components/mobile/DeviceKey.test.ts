import { describe, expect, it } from 'vitest';
import { render } from 'svelte/server';
import DeviceKey from './DeviceKey.svelte';
import src from './DeviceKey.svelte?raw';
import { DeviceKeyModel } from '../../mobile/device-key.svelte';
import { declOf } from '../../../test/css';
import type { DeviceKey as Key } from '../../types';

const key = (over: Partial<Key> = {}): Key => ({
  publicKey: 'ssh-rsa AAAAB3 overseer',
  fingerprint: 'SHA256:current',
  installCommand: 'echo ssh-rsa >> ~/.ssh/authorized_keys',
  kind: 'rsa-3072',
  weak: false,
  previous: null,
  ...over,
});

function html(setup: (m: DeviceKeyModel) => void = () => {}): string {
  const model = new DeviceKeyModel(() => null);
  setup(model);
  let out = render(DeviceKey, { props: { model } }).body;
  for (let prev = ''; prev !== out; ) {
    prev = out;
    out = out.replace(/<!--[\s\S]*?--!?>/g, '');
  }
  return out;
}

describe('DeviceKey', () => {
  it('shows a loading line until the key is there', () => {
    expect(html()).toContain('Creating the device key');
  });

  it('shows the load error', () => {
    const out = html((m) => (m.error = 'keystore locked'));
    expect(out).toContain('keystore locked');
    expect(out).toContain('role="alert"');
  });

  it('shows the key type, public key and fingerprint without a warning on a strong key', () => {
    const out = html((m) => (m.key = key()));
    expect(out).toContain('RSA 3072');
    expect(out).toContain('ssh-rsa AAAAB3 overseer');
    expect(out).toContain('SHA256:current');
    expect(out).not.toContain('considered weak');
    expect(out).not.toContain('Previous key');
  });

  it('warns on a weak key and names its type', () => {
    const out = html((m) => (m.key = key({ kind: 'ed25519', weak: true })));
    expect(out).toContain('This key type is considered weak');
    expect(out).toContain('Ed25519 keys are considered weak');
    expect(out).toContain('NSA advisory');
  });

  it('offers a New key button first and no radio list', () => {
    const out = html((m) => (m.key = key()));
    expect(out).toContain('Create a new key');
    expect(out).not.toContain('type="radio"');
  });

  it('lists the four types with RSA 3072 recommended and Ed25519 not, RSA 3072 picked', () => {
    const out = html((m) => {
      m.key = key();
      m.start();
    });
    expect(out.match(/type="radio"/g)).toHaveLength(4);
    for (const label of ['RSA 3072', 'RSA 4096', 'ECDSA P-384', 'Ed25519']) expect(out).toContain(`>${label}<`);
    expect(out).toMatch(/class="tag good svelte-[^"]*">recommended</);
    expect(out).toMatch(/class="tag bad svelte-[^"]*">not recommended</);
    expect(out).toMatch(/value="rsa-3072"[^>]*checked/);
    expect(out).toContain('Generate');
    expect(out).toContain('Cancel');
    expect(out).toContain('authorized_keys');
  });

  it('asks for a second tap once armed, naming the type', () => {
    const out = html((m) => {
      m.key = key();
      m.start();
      m.pick('ecdsa-p384');
      m.armed = true;
    });
    expect(out).toContain('Tap again to generate a ECDSA P-384 key');
  });

  it('disables the controls and says it works while the key is made', () => {
    const out = html((m) => {
      m.key = key();
      m.start();
      m.busy = true;
    });
    expect(out).toContain('Generating the key');
    expect((out.match(/disabled/g) ?? []).length).toBeGreaterThanOrEqual(6);
  });

  it('shows a generation error inline next to the form', () => {
    const out = html((m) => {
      m.key = key();
      m.start();
      m.error = 'unknown key type: x';
    });
    expect(out).toContain('unknown key type: x');
    expect(out).toContain('Generate');
  });

  it('shows the error of forgetting the previous key when the form is closed', () => {
    const out = html((m) => {
      m.key = key();
      m.error = 'disk full';
    });
    expect(out).toContain('disk full');
  });

  it('shows the previous key with its fingerprint and a Forget button', () => {
    const out = html((m) => (m.key = key({ previous: { publicKey: 'ssh-ed25519 AAAA', fingerprint: 'SHA256:old', kind: 'ed25519' } })));
    expect(out).toContain('Previous key');
    expect(out).toContain('Ed25519 · Fingerprint');
    expect(out).toContain('SHA256:old');
    expect(out).toContain('Forget previous key');
  });

  it('CSS guard: keeps 44px touch targets and theme tokens', () => {
    expect(declOf(src, '.kind-row', 'min-height')).toBe('44px');
    expect(declOf(src, '.actions .btn', 'min-height')).toBe('44px');
    expect(declOf(src, '.warn', 'border-left')).toContain('var(--st-paused)');
  });
});
