import { flushPromises, mount } from '@vue/test-utils';
import { createPinia, setActivePinia } from 'pinia';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { defineComponent } from 'vue';

vi.mock('@/api/wrapper', () => ({
  wrappedClient: { GET: vi.fn(), POST: vi.fn(), PATCH: vi.fn(), DELETE: vi.fn() },
}));

import UsersPanel from '@/components/settings/UsersPanel.vue';
import { useUiStore } from '@/stores/ui';
import { type UserDto, useUsersStore } from '@/stores/users';
import { useWorkspaceStore } from '@/stores/workspace';

const USER = { id: 'u-1', username: 'ana', display_name: 'Ana' } as unknown as UserDto;

const WorkspaceAccessEditor = defineComponent({
  name: 'WorkspaceAccessEditor',
  props: ['workspaces', 'roles', 'options'],
  emits: ['assign', 'assignMany', 'remove'],
  template: '<div data-wsa />',
});

async function mountExpanded() {
  const users = useUsersStore();
  const ws = useWorkspaceStore();
  vi.spyOn(users, 'loadUsers').mockResolvedValue(undefined);
  vi.spyOn(ws, 'loadAdminWorkspaces').mockResolvedValue();
  users.users = [USER];
  users.memberships = { [USER.id]: { acme: 'member' } };
  ws.adminWorkspaces = [
    { slug: 'acme', name: 'Acme' },
    { slug: 'beta', name: 'Beta' },
    { slug: 'gamma', name: 'Gamma' },
  ] as unknown as typeof ws.adminWorkspaces;
  const reload = vi.spyOn(users, 'loadMemberships').mockResolvedValue({});
  const add = vi.spyOn(ws, 'addMember').mockResolvedValue(true);
  const update = vi.spyOn(ws, 'updateMemberRole').mockResolvedValue(true);

  const wrapper = mount(UsersPanel, {
    global: { stubs: { WorkspaceAccessEditor, ConfirmDialog: true } },
  });
  (wrapper.vm as unknown as { toggleManage: (u: UserDto) => void }).toggleManage(USER);
  await flushPromises();

  const banner = vi.spyOn(useUiStore(), 'showBanner');
  const assignMany = async (slugs: string[], role: string) => {
    wrapper.findComponent(WorkspaceAccessEditor).vm.$emit('assignMany', slugs, role);
    await flushPromises();
  };

  return { reload, add, update, banner, assignMany };
}

describe('UsersPanel bulk workspace access', () => {
  beforeEach(() => {
    setActivePinia(createPinia());
    vi.clearAllMocks();
  });

  it('adds or updates per current role, reloads once and reports one success', async () => {
    const { reload, add, update, banner, assignMany } = await mountExpanded();

    await assignMany(['acme', 'beta'], 'admin');

    expect(update.mock.calls).toEqual([['acme', USER.id, 'admin']]);
    expect(add.mock.calls).toEqual([['beta', USER.id, 'admin']]);
    expect(reload).toHaveBeenCalledTimes(1);
    expect(banner.mock.calls).toEqual([["Ana's access updated", 'success']]);
  });

  it('keeps going past failures and names the failed workspaces', async () => {
    const { reload, add, banner, assignMany } = await mountExpanded();
    add.mockResolvedValueOnce(false).mockRejectedValueOnce(new Error('offline'));

    await assignMany(['beta', 'gamma', 'acme'], 'admin');

    expect(add).toHaveBeenCalledTimes(2);
    expect(reload).toHaveBeenCalledTimes(1);
    expect(banner.mock.calls).toEqual([["Couldn't update access for Beta, Gamma", 'error']]);
  });
});
