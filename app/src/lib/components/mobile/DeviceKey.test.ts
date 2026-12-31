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
  keys: [{ publicKey: 'ssh-rsa AAAAB3 overseer', fingerprint: 'SHA256:current', kind: 'rsa-3072', weak: false }],
  previous: [],
  hosts: [],
  ...over,
});

const ml = (over: Partial<Key> = {}): Key =>
  key({
    kind: 'mldsa44-ed25519',
    publicKey: 'ssh-mldsa44-ed25519 ' + 'A'.repeat(3000) + 'TAIL overseer',
    fingerprint: 'SHA256:ml',
    keys: [
      { publicKey: 'ssh-mldsa44-ed25519 ' + 'A'.repeat(3000) + 'TAIL overseer', fingerprint: 'SHA256:ml', kind: 'mldsa44-ed25519', weak: false },
      { publicKey: 'ssh-rsa AAAAB3fallback overseer', fingerprint: 'SHA256:fb', kind: 'rsa-3072', weak: false },
    ],
    ...over,
  });

const old = { publicKey: 'ssh-ed25519 AAAA', fingerprint: 'SHA256:old', kind: 'ed25519', weak: true };
const host = (id: string, label: string) => ({ id, label, host: `${id}.lan`, port: 22, user: 'a', auth: 'key' as const, rememberPassword: false });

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
  it('says why the previous key is missing and lets the user forget it', () => {
    const out = html((m) => (m.key = key({ previousError: 'not a key' })));
    expect(out).toContain('The previous key cannot be read');
    expect(out).toContain('not a key');
    expect(out.match(/Forget old key on this phone/g)).toHaveLength(1);
    expect(html((m) => (m.key = key()))).not.toContain('Forget old key');
    expect(html((m) => (m.key = key({ previous: [old], previousError: 'x' }))).match(/Forget old key on this phone/g)).toHaveLength(1);
  });

  it('shows a loading line until the key is there', () => {
    expect(html()).toContain('Creating the device key');
  });

  it('shows the load error', () => {
    const out = html((m) => (m.error = 'keystore locked'));
    expect(out).toContain('keystore locked');
    expect(out).toContain('role="alert"');
    expect(out).toContain('Retry');
    expect(out).toContain('Create a new key');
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
    const out = html((m) => (m.key = key({ kind: 'ed25519', weak: true, keys: [{ publicKey: 'ssh-ed25519 AAAA', fingerprint: 'SHA256:w', kind: 'ed25519', weak: true }] })));
    expect(out).toContain('This key type is considered weak');
    expect(out).toContain('Ed25519 keys are considered weak');
    expect(out).toContain('NSA advisory');
  });

  it('offers a New key button first and no radio list', () => {
    const out = html((m) => (m.key = key()));
    expect(out).toContain('Create a new key');
    expect(out).not.toContain('type="radio"');
  });

  it('lists the five types with ML-DSA-44 + Ed25519 recommended and Ed25519 not, ML-DSA-44 picked', () => {
    const out = html((m) => {
      m.key = key();
      m.start();
    });
    expect(out.match(/type="radio"/g)).toHaveLength(5);
    for (const label of ['ML-DSA-44 + Ed25519', 'RSA 3072', 'RSA 4096', 'ECDSA P-384', 'Ed25519']) expect(out).toContain(`>${label}<`);
    expect(out).toMatch(/class="tag good svelte-[^"]*">recommended</);
    expect(out).toMatch(/class="tag bad svelte-[^"]*">not recommended</);
    expect(out).toMatch(/value="mldsa44-ed25519"[^>]*checked/);
    expect(out).toContain('includes an RSA 3072 key as a fallback');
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

  it('shows the previous key with its fingerprint and a Forget button, and no servers list without saved hosts', () => {
    const out = html((m) => (m.key = key({ previous: [old] })));
    expect(out).toContain('Previous key');
    expect(out).toContain('Ed25519 · Fingerprint');
    expect(out).toContain('SHA256:old');
    expect(out).toContain('Forget old key on this phone');
    expect(out).toContain('Paired servers');
    expect(out).toContain('No saved servers');
  });

  it('collapses a long ML-DSA public key and shows the RSA fallback as a secondary line', () => {
    const out = html((m) => (m.key = ml()));
    expect(out).toContain('ML-DSA-44 + Ed25519');
    expect(out).toContain('Post-quantum key, accepted by OpenSSH 10.6 and later');
    expect(out).toContain('ssh-mldsa44-ed25519 AAAA');
    expect(out).not.toContain('A'.repeat(200));
    expect(out).toContain('TAIL overseer');
    expect(out).toContain('Show full key');
    expect(out).toContain('ssh-rsa AAAAB3fallback overseer');
    expect(out).toContain('Copy public keys');
  });

  it('lists the RSA key stock OpenSSH accepts before the ML-DSA key', () => {
    const out = html((m) => (m.key = ml()));
    expect(out.indexOf('ssh-rsa AAAAB3fallback')).toBeGreaterThan(-1);
    expect(out.indexOf('ssh-rsa AAAAB3fallback')).toBeLessThan(out.indexOf('ssh-mldsa44-ed25519'));
    expect(out.indexOf('RSA 3072')).toBeLessThan(out.indexOf('ML-DSA-44 + Ed25519'));
    expect(out.match(/accepted by OpenSSH 10\.6/g)).toHaveLength(1);
  });

  it('shows the whole key once expanded', () => {
    const out = html((m) => {
      m.key = ml();
      m.expanded = true;
    });
    expect(out).toContain('A'.repeat(3000));
    expect(out).toContain('Hide full key');
  });

  it('offers no expand button when every key is short', () => {
    expect(html((m) => (m.key = key()))).not.toContain('Show full key');
  });

  it('puts the weak warning on the primary key only', () => {
    const w = { publicKey: 'ssh-ed25519 AAAA', fingerprint: 'SHA256:w', kind: 'ed25519', weak: true };
    const out = html((m) => (m.key = key({ weak: true, kind: 'ed25519', keys: [w, { ...w, fingerprint: 'SHA256:w2' }] })));
    expect(out.match(/This key type is considered weak/g)).toHaveLength(1);
  });

  function servers(status: Partial<Record<string, Partial<Key['hosts'][number]>>>, over: (m: DeviceKeyModel) => void = () => {}): string {
    return html((m) => {
      m.key = ml({
        previous: [old],
        hosts: Object.entries(status).map(([id, h]) => ({ id, sent: false, accepted: [], oldRemoved: false, ...h })),
      });
      m.hosts = [host('h1', 'Workstation'), host('h2', 'GPU box'), host('h3', 'Laptop'), host('h4', 'Old NAS')];
      over(m);
    });
  }

  it('lists every saved host with its status, from the key the daemon returned', () => {
    const out = servers({
      h2: { sent: true, accepted: ['mldsa44-ed25519', 'rsa-3072'] },
      h3: { sent: true, accepted: ['rsa-3072'] },
      h4: { sent: true, accepted: ['rsa-3072'], oldRemoved: true },
    });
    for (const label of ['Workstation', 'GPU box', 'Laptop', 'Old NAS']) expect(out).toContain(label);
    expect(out).toContain('Not sent');
    expect(out).toContain('New key works (ML-DSA)');
    expect(out).toContain('New key works (RSA fallback — server is older than OpenSSH 10.6)');
    expect(out).toContain('Old key removed');
    expect(out).toContain('Send to all');
  });

  it('offers Send new key until sent, then Send again and Remove old key, and nothing once removed', () => {
    const out = servers({ h2: { sent: true, accepted: ['rsa-3072'] }, h4: { sent: true, accepted: [], oldRemoved: true } });
    expect(out.match(/Send new key</g)).toHaveLength(2);
    expect(out.match(/Send again</g)).toHaveLength(1);
    expect(out.match(/Remove old key</g)).toHaveLength(1);
  });

  it('shows sending and removing, disables that host and shows its error inline', () => {
    const out = servers({ h2: { sent: true, accepted: ['rsa-3072'] } }, (m) => {
      m.working = { h1: 'send', h2: 'remove' };
      m.hostErrors = { h3: 'o.lan is not paired yet: connect to it once from this phone first' };
    });
    expect(out).toContain('Sending…');
    expect(out).toContain('Removing the old key…');
    expect(out).toContain('is not paired yet');
    expect(out).toMatch(/role="alert"[^>]*>[^<]*not paired yet/);
    expect(out).toMatch(/disabled[^>]*>Send new key/);
    expect(out).toMatch(/disabled[^>]*>Remove old key/);
  });

  it('does not say ML-DSA for a key that is not ML-DSA', () => {
    const out = html((m) => {
      m.key = key({ previous: [old], hosts: [{ id: 'h1', sent: true, accepted: ['rsa-3072'], oldRemoved: false }] });
      m.hosts = [host('h1', 'Workstation')];
    });
    expect(out).toContain('New key works');
    expect(out).not.toContain('ML-DSA)');
    expect(out).not.toContain('RSA fallback');
  });

  it('asks for a second tap to forget and names the hosts not done yet', () => {
    const out = servers({ h1: { sent: true, accepted: ['rsa-3072'], oldRemoved: true }, h2: { sent: true, accepted: ['rsa-3072'] } }, (m) => (m.forgetArmed = true));
    expect(out).toContain('Not done yet: GPU box, Laptop, Old NAS. Tap again to forget the old key anyway.');
    expect(out).not.toContain('Not done yet: Workstation');
    expect(out).toContain('>Tap again to forget the old key<');
  });

  it('asks for a plain confirmation once every host is done', () => {
    const out = html((m) => {
      m.key = ml({ previous: [old] });
      m.forgetArmed = true;
    });
    expect(out).toContain('Tap again to forget the old key');
    expect(out).not.toContain('Not done yet');
  });

  it('CSS guard: keeps 44px touch targets and theme tokens', () => {
    expect(declOf(src, '.kind-row', 'min-height')).toBe('44px');
    expect(declOf(src, '.actions .btn', 'min-height')).toBe('44px');
    expect(declOf(src, '.row-actions .btn', 'min-height')).toBe('44px');
    expect(declOf(src, '.warn', 'border-left')).toContain('var(--st-paused)');
  });
});
