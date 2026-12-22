import { flushPromises, mount } from '@vue/test-utils';
import { createPinia, setActivePinia } from 'pinia';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { defineComponent } from 'vue';

vi.mock('@/api/wrapper', () => ({
  wrappedClient: { GET: vi.fn(), POST: vi.fn(), PATCH: vi.fn(), DELETE: vi.fn() },
}));

import ApiKeysPanel from '@/components/settings/ApiKeysPanel.vue';
import { type ApiKeyDto, type ApiKeyGrantDto, useApiKeysStore } from '@/stores/apiKeys';
import { useUiStore } from '@/stores/ui';
import { useWorkspaceStore } from '@/stores/workspace';

const KEY = {
  id: 'key-1',
  name: 'ci',
  type: 'personal',
  is_global: false,
  scopes: [],
} as unknown as ApiKeyDto;

const workspaceGrant = (slug: string, role: string): ApiKeyGrantDto =>
  ({
    id: `grant-${slug}`,
    resource_kind: 'workspace',
    workspace_slug: slug,
    resource_label: slug,
    role,
  }) as unknown as ApiKeyGrantDto;

const WorkspaceAccessEditor = defineComponent({
  name: 'WorkspaceAccessEditor',
  props: ['workspaces', 'roles', 'options'],
  emits: ['assign', 'assignMany', 'remove'],
  template: '<div data-wsa />',
});

function deferred<T>() {
  let resolve: (value: T) => void = () => {};
  const promise = new Promise<T>((r) => {
    resolve = r;
  });
  return { promise, resolve };
}

async function mountExpanded() {
  const keys = useApiKeysStore();
  const ws = useWorkspaceStore();
  vi.spyOn(keys, 'loadKeys').mockResolvedValue();
  vi.spyOn(ws, 'loadAdminWorkspaces').mockResolvedValue();
  keys.keys = [KEY];
  const loadGrants = vi.spyOn(keys, 'loadKeyGrants').mockResolvedValue([]);

  const wrapper = mount(ApiKeysPanel, {
    global: { stubs: { WorkspaceAccessEditor, ScopeGrid: true, ConfirmDialog: true } },
  });
  (wrapper.vm as unknown as { toggleExpand: (id: string) => void }).toggleExpand(KEY.id);
  await flushPromises();

  return { wrapper, keys, loadGrants };
}

describe('ApiKeysPanel workspace access', () => {
  beforeEach(() => {
    setActivePinia(createPinia());
    vi.clearAllMocks();
  });

  it('keeps the access editor mounted while a role change reloads the grants', async () => {
    const { wrapper, keys, loadGrants } = await mountExpanded();
    expect(wrapper.find('[data-wsa]').exists()).toBe(true);

    vi.spyOn(keys, 'setKeyWorkspaceRole').mockResolvedValue(true);
    const reload = deferred<ApiKeyGrantDto[]>();
    loadGrants.mockReturnValueOnce(reload.promise);

    wrapper.findComponent(WorkspaceAccessEditor).vm.$emit('assign', 'ws-a', 'editor');
    await flushPromises();

    expect(wrapper.find('[data-wsa]').exists()).toBe(true);
    expect(wrapper.text()).not.toContain('Loading access');

    reload.resolve([workspaceGrant('ws-a', 'editor')]);
    await flushPromises();

    expect(wrapper.findComponent(WorkspaceAccessEditor).props('roles')).toEqual({ 'ws-a': 'editor' });
  });

  it('shows the loading placeholder only until the first grants arrive', async () => {
    const keys = useApiKeysStore();
    const ws = useWorkspaceStore();
    vi.spyOn(keys, 'loadKeys').mockResolvedValue();
    vi.spyOn(ws, 'loadAdminWorkspaces').mockResolvedValue();
    keys.keys = [KEY];
    const first = deferred<ApiKeyGrantDto[]>();
    vi.spyOn(keys, 'loadKeyGrants').mockReturnValueOnce(first.promise);

    const wrapper = mount(ApiKeysPanel, {
      global: { stubs: { WorkspaceAccessEditor, ScopeGrid: true, ConfirmDialog: true } },
    });
    (wrapper.vm as unknown as { toggleExpand: (id: string) => void }).toggleExpand(KEY.id);
    await flushPromises();

    expect(wrapper.text()).toContain('Loading access');
    expect(wrapper.find('[data-wsa]').exists()).toBe(false);

    first.resolve([]);
    await flushPromises();

    expect(wrapper.find('[data-wsa]').exists()).toBe(true);
  });
});

describe('ApiKeysPanel bulk workspace access', () => {
  beforeEach(() => {
    setActivePinia(createPinia());
    vi.clearAllMocks();
  });

  async function setup() {
    const mounted = await mountExpanded();
    useWorkspaceStore().adminWorkspaces = [
      { slug: 'ws-a', name: 'Alpha' },
      { slug: 'ws-b', name: 'Bravo' },
    ] as unknown as ReturnType<typeof useWorkspaceStore>['adminWorkspaces'];
    mounted.loadGrants.mockClear();
    const set = vi.spyOn(mounted.keys, 'setKeyWorkspaceRole').mockResolvedValue(true);
    const banner = vi.spyOn(useUiStore(), 'showBanner');
    const assignMany = async () => {
      mounted.wrapper.findComponent(WorkspaceAccessEditor).vm.$emit('assignMany', ['ws-a', 'ws-b'], 'viewer');
      await flushPromises();
    };

    return { ...mounted, set, banner, assignMany };
  }

  it('grants each selected workspace, then reloads the grants once', async () => {
    const { wrapper, loadGrants, set, banner, assignMany } = await setup();

    await assignMany();

    expect(set.mock.calls).toEqual([
      [KEY.id, 'ws-a', 'viewer'],
      [KEY.id, 'ws-b', 'viewer'],
    ]);
    expect(loadGrants).toHaveBeenCalledTimes(1);
    expect(banner.mock.calls).toEqual([['Access updated', 'success']]);
    expect(wrapper.find('[data-wsa]').exists()).toBe(true);
  });

  it('names the failed workspaces on partial failure', async () => {
    const { keys, loadGrants, set, banner, assignMany } = await setup();
    set.mockImplementationOnce(async () => {
      keys.error = 'Not allowed';
      return false;
    });

    await assignMany();

    expect(set).toHaveBeenCalledTimes(2);
    expect(loadGrants).toHaveBeenCalledTimes(1);
    expect(banner.mock.calls).toEqual([["Couldn't update access for Alpha: Not allowed", 'error']]);
  });
});
