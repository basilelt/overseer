import { afterEach, describe, expect, it, vi } from 'vitest';
import { render } from 'svelte/server';
import Host from '../../../test/PanelShellHost.svelte';

const mode = vi.hoisted(() => ({ phone: false }));
vi.mock('../../mobile/phone.svelte', () => ({ phoneOrMobile: () => mode.phone }));

function rendered(phone: boolean) {
  mode.phone = phone;
  return render(Host, { props: { onclose: () => {} } }).body;
}

afterEach(() => {
  mode.phone = false;
  vi.restoreAllMocks();
});

describe('PanelShell', () => {
  it('renders a full-screen sheet with a close button and compact content on a phone', () => {
    const h = rendered(true);
    expect(h).toContain('class="sheet ');
    expect(h).toContain('aria-label="Panel title"');
    expect(h).toContain('aria-label="Close"');
    expect(h).toContain('content:compact');
    expect(h).not.toContain('Open in tab');
  });

  it('renders a modal with an open-in-tab footer on desktop', () => {
    const h = rendered(false);
    expect(h).not.toContain('class="sheet ');
    expect(h).toContain('content:full');
    expect(h).toContain('Open in tab');
  });
});
