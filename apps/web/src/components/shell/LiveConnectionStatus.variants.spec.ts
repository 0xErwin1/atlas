import { mount } from '@vue/test-utils';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { nextTick } from 'vue';
import LiveConnectionStatus from '@/components/shell/LiveConnectionStatus.vue';
import type { LiveConnectionState, WorkspaceLiveUpdateHandlers } from '@/lib/workspaceLiveUpdates';

let handlers: WorkspaceLiveUpdateHandlers | null = null;

vi.mock('@/composables/useLiveUpdates', () => ({
  useLiveUpdates: (_ws: unknown, subscriber: WorkspaceLiveUpdateHandlers) => {
    handlers = subscriber;
    subscriber.onConnectionState?.('connected');
  },
}));

async function announce(state: LiveConnectionState): Promise<void> {
  handlers?.onConnectionState?.(state);
  await nextTick();
}

describe('LiveConnectionStatus variants', () => {
  beforeEach(() => {
    handlers = null;
  });

  it('chip always names the state, healthy or not', async () => {
    const wrapper = mount(LiveConnectionStatus, {
      props: { ws: 'atlas', variant: 'chip' },
      global: { stubs: { Icon: true } },
    });

    expect(wrapper.get('.atl-live-status').text()).toBe('Connected');

    await announce('reconnecting');
    expect(wrapper.get('.atl-live-status').text()).toBe('Reconnecting…');

    await announce('offline');
    expect(wrapper.get('.atl-live-status').text()).toBe('Offline');
  });

  it('dot stays visible while healthy and carries the state as its label', async () => {
    const wrapper = mount(LiveConnectionStatus, {
      props: { ws: 'atlas', variant: 'dot' },
      global: { stubs: { Icon: true } },
    });

    expect(wrapper.get('.atl-live-status').attributes('aria-label')).toBe('Live updates: connected');
    expect(wrapper.get('.atl-live-diamond').classes()).toContain('ok');

    await announce('offline');
    expect(wrapper.get('.atl-live-diamond').classes()).toContain('bad');
  });
});
