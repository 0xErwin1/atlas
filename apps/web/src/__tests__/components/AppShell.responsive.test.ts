import { mount } from '@vue/test-utils';
import { createPinia, setActivePinia } from 'pinia';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { h } from 'vue';

vi.mock('vue-router', () => ({
  useRoute: () => ({ name: 'notes' }),
  useRouter: () => ({ push: vi.fn() }),
}));

import ContextSidebar from '@/components/shell/ContextSidebar.vue';
import { useUiStore } from '@/stores/ui';
import { useWorkspaceStore } from '@/stores/workspace';
import AppShell from '@/views/AppShell.vue';

function setViewportWidth(width: number): void {
  Object.defineProperty(window, 'innerWidth', { value: width, configurable: true, writable: true });
  window.dispatchEvent(new Event('resize'));
}

const stubs = {
  teleport: true,
  AppRail: { template: '<div data-stub="rail" />' },
  ContextSidebar: { template: '<aside data-stub="sidebar"><slot /></aside>' },
  InspectorDock: { template: '<aside data-stub="inspector" />' },
  MobileTabBar: { template: '<nav data-stub="tabbar" />' },
  ShareDialog: {
    name: 'ShareDialog',
    props: ['visibility'],
    emits: ['update:visibility', 'close'],
    template: '<div />',
  },
  BannerToast: { template: '<div />' },
  EmptyState: { template: '<div data-stub="empty" />' },
};

function mountShell(props: Record<string, unknown> = {}, withSidebar = true, withRealSidebar = false) {
  return mount(AppShell, {
    props,
    slots: {
      default: () => h('div', { 'data-test': 'main' }, 'MAIN'),
      ...(withSidebar ? { sidebar: () => h('div', { 'data-test': 'tree' }, 'TREE') } : {}),
      ...(withRealSidebar
        ? { 'sidebar-footer': () => h('div', { 'data-test': 'sidebar-footer' }, 'FOOTER') }
        : {}),
    },
    global: {
      stubs: {
        ...stubs,
        ...(withRealSidebar ? { ContextSidebar, WorkspaceSwitcher: true } : {}),
      },
    },
  });
}

describe('AppShell responsive layout', () => {
  beforeEach(() => {
    setActivePinia(createPinia());
  });

  it('renders the desktop rail and no tab bar above the mobile breakpoint', () => {
    setViewportWidth(1280);
    const wrapper = mountShell();

    expect(wrapper.find('[data-stub="rail"]').exists()).toBe(true);
    expect(wrapper.find('[data-stub="tabbar"]').exists()).toBe(false);
  });

  it('swaps to the bottom tab bar and drops desktop chrome on mobile', () => {
    setViewportWidth(390);
    const wrapper = mountShell();

    expect(wrapper.find('[data-stub="tabbar"]').exists()).toBe(true);
    expect(wrapper.find('[data-stub="rail"]').exists()).toBe(false);
    expect(wrapper.find('[data-stub="inspector"]').exists()).toBe(false);
  });

  it('shows the sidebar slot as the primary pane on mobile by default', () => {
    setViewportWidth(390);
    const wrapper = mountShell();

    expect(wrapper.find('[data-test="tree"]').exists()).toBe(true);
    expect(wrapper.find('[data-test="main"]').exists()).toBe(false);
  });

  it('shows the main slot as the primary pane on mobile when mobileDetail is set', () => {
    setViewportWidth(390);
    const wrapper = mountShell({ mobileDetail: true });

    expect(wrapper.find('[data-test="main"]').exists()).toBe(true);
    expect(wrapper.find('[data-test="tree"]').exists()).toBe(false);
  });

  it('shows the main slot on mobile when the view has no sidebar', () => {
    setViewportWidth(390);
    const wrapper = mountShell({}, false);

    expect(wrapper.find('[data-test="main"]').exists()).toBe(true);
  });

  it('persists project visibility changes from the share dialog', async () => {
    setViewportWidth(1280);
    const ui = useUiStore();
    const workspace = useWorkspaceStore();
    workspace.setActiveWorkspace('atlas');
    workspace.projects = [
      { slug: 'roadmap', name: 'Roadmap', task_prefix: 'RD', workspace_id: 'w1', visibility: 'private' },
    ];
    const updateProject = vi.spyOn(workspace, 'updateProject').mockResolvedValue(true);
    ui.openShare('Roadmap', 'roadmap');

    const wrapper = mountShell();
    await wrapper.vm.$nextTick();

    const share = wrapper.findComponent({ name: 'ShareDialog' });
    expect(share.props('visibility')).toBe('private');

    share.vm.$emit('update:visibility', 'public');
    await wrapper.vm.$nextTick();

    expect(updateProject).toHaveBeenCalledWith('atlas', 'roadmap', { visibility: 'public' });
  });

  it('keeps rendering both panes on desktop', () => {
    setViewportWidth(1280);
    const wrapper = mountShell();

    expect(wrapper.find('[data-test="main"]').exists()).toBe(true);
    expect(wrapper.find('[data-test="tree"]').exists()).toBe(true);
  });

  it('omits the real resize separator when the desktop sidebar is collapsed or mobile shell is active', () => {
    setViewportWidth(1280);
    const ui = useUiStore();
    ui.sidebarCollapsed = true;

    const collapsed = mountShell({}, true, true);
    expect(collapsed.find('[role="separator"]').exists()).toBe(false);
    collapsed.unmount();

    ui.sidebarCollapsed = false;
    setViewportWidth(390);
    const mobile = mountShell({}, true, true);
    expect(mobile.find('[role="separator"]').exists()).toBe(false);
    mobile.unmount();
  });

  it('keeps the footer and shrinkable main pane when the real sidebar reaches its 480px maximum', async () => {
    setViewportWidth(1280);
    const wrapper = mountShell({}, true, true);
    wrapper.element.style.width = '600px';

    await wrapper.get('[role="separator"]').trigger('keydown', { key: 'End' });

    expect(wrapper.get('aside').attributes('style')).toContain('width: 480px');
    expect(wrapper.find('[data-test="sidebar-footer"]').exists()).toBe(true);
    expect(wrapper.get('main').classes()).toContain('min-w-0');
  });

  function mountWithInspector() {
    return mount(AppShell, {
      slots: {
        default: () => h('div', { 'data-test': 'main' }, 'MAIN'),
        sidebar: () => h('div', { 'data-test': 'tree' }, 'TREE'),
        'inspector-properties': () => h('div', { 'data-test': 'props' }, 'PROPS'),
      },
      global: { stubs },
    });
  }

  it('surfaces the inspector as a Details bottom sheet on mobile when open', () => {
    setViewportWidth(390);
    const ui = useUiStore();
    ui.inspectorOpen = true;

    const wrapper = mountWithInspector();

    expect(wrapper.find('[role="dialog"]').exists()).toBe(true);
    expect(wrapper.text()).toContain('Details');
    expect(wrapper.find('[data-test="props"]').exists()).toBe(true);
    expect(wrapper.find('[data-stub="inspector"]').exists()).toBe(false);
  });

  it('does not show the Details sheet on mobile when the inspector is closed', () => {
    setViewportWidth(390);
    const ui = useUiStore();
    ui.inspectorOpen = false;

    const wrapper = mountWithInspector();

    expect(wrapper.find('[role="dialog"]').exists()).toBe(false);
    expect(wrapper.find('[data-test="props"]').exists()).toBe(false);
  });

  it('uses the desktop inspector dock above the breakpoint', () => {
    setViewportWidth(1280);
    const ui = useUiStore();
    ui.inspectorOpen = true;

    const wrapper = mountWithInspector();

    expect(wrapper.find('[data-stub="inspector"]').exists()).toBe(true);
    expect(wrapper.find('[role="dialog"]').exists()).toBe(false);
  });
});
