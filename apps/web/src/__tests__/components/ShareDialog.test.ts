import { mount } from '@vue/test-utils';
import { createPinia, setActivePinia } from 'pinia';
import { beforeEach, describe, expect, it, vi } from 'vitest';

const { GET, POST, DELETE } = vi.hoisted(() => ({
  GET: vi.fn(),
  POST: vi.fn(),
  DELETE: vi.fn(),
}));

vi.mock('@/api/wrapper', () => ({
  wrappedClient: { GET, POST, DELETE },
}));

import ShareDialog from '@/components/share/ShareDialog.vue';
import { resetPlatformTransportForTest, setPlatformTransport } from '@/platform/transport';
import { useShareStore } from '@/stores/share';
import { fakePlatformTransport } from '../helpers/platformTransport';

const grant = (id: string, type: 'user' | 'api_key', principalId: string, role: string) => ({
  id,
  principal: { type, id: principalId },
  role,
  created_at: '2026-01-01T00:00:00Z',
});

const mountDialog = (props: Partial<InstanceType<typeof ShareDialog>['$props']> = {}) =>
  mount(ShareDialog, {
    props: {
      open: true,
      ws: 'acme',
      resourceLabel: 'PRD — Atlas · note',
      visibility: 'workspace',
      ...props,
    },
    global: { stubs: { teleport: true } },
  });

const member = (type: 'user' | 'api_key', id: string, display: string) => ({
  principal_type: type,
  id,
  display,
});

describe('ShareDialog (REQ-W26/W27)', () => {
  beforeEach(() => {
    setActivePinia(createPinia());
    vi.clearAllMocks();
    GET.mockImplementation((path: string) => {
      if (path === '/api/v2/acta/workspaces/{ws}/members') {
        return Promise.resolve({
          data: [
            member('user', 'u1', 'Ada Lovelace'),
            member('user', 'u9', 'Grace Hopper'),
            member('api_key', 'k2', 'ci-bot'),
          ],
        });
      }
      if (path === '/api/v2/custos/personal-api-keys' || path === '/api/v2/custos/agent-api-keys') {
        return Promise.resolve({
          data: { items: [], has_more: false },
        });
      }
      if (path === '/api/v2/custos/workspaces/{ws}/groups') {
        return Promise.resolve({ data: [] });
      }
      return Promise.resolve({
        data: {
          items: [grant('g1', 'user', 'u1', 'editor'), grant('g2', 'api_key', 'k1', 'editor')],
          has_more: false,
        },
      });
    });
  });

  it('loads and lists grants when opened', async () => {
    const wrapper = mountDialog();
    await vi.waitFor(() => expect(useShareStore().grants).toHaveLength(2));
    await wrapper.vm.$nextTick();

    const rows = wrapper.findAll('[data-grant-row]');
    expect(rows).toHaveLength(2);
  });

  it('marks the agent grant with the agent badge', async () => {
    const wrapper = mountDialog();
    await vi.waitFor(() => expect(useShareStore().grants).toHaveLength(2));
    await wrapper.vm.$nextTick();

    const agentRow = wrapper.find('[data-grant-row][data-principal-type="api_key"]');
    expect(agentRow.exists()).toBe(true);
    expect(agentRow.findComponent({ name: 'AgentBadge' }).exists()).toBe(true);
  });

  it('emits visibility updates when a project general access option is clicked', async () => {
    const wrapper = mountDialog({ projectSlug: 'roadmap' });
    await wrapper.vm.$nextTick();

    expect(wrapper.find('[data-visibility="public"]').exists()).toBe(true);

    await wrapper.find('[data-visibility="private"]').trigger('click');
    await wrapper.find('[data-visibility="public"]').trigger('click');

    expect(wrapper.emitted('update:visibility')).toEqual([['private'], ['public']]);
    expect(POST).not.toHaveBeenCalled();
  });

  it('disables general access options when the current resource cannot persist visibility', async () => {
    const wrapper = mountDialog();
    await wrapper.vm.$nextTick();

    const privateOpt = wrapper.find<HTMLButtonElement>('[data-visibility="private"]');
    expect(privateOpt.element.disabled).toBe(true);

    await privateOpt.trigger('click');

    expect(wrapper.emitted('update:visibility')).toBeUndefined();
    expect(wrapper.text()).toContain('General access can be changed from project sharing.');
  });

  it('filters loaded members by display and adds a viewer grant on selection', async () => {
    const wrapper = mountDialog();
    await vi.waitFor(() => expect(useShareStore().members).toHaveLength(3));
    await wrapper.vm.$nextTick();

    const input = wrapper.find('[data-member-search]');
    await input.setValue('grace');
    await wrapper.vm.$nextTick();

    const options = wrapper.findAll('[data-member-option]');
    expect(options).toHaveLength(1);
    expect(options[0]?.text()).toContain('Grace Hopper');

    POST.mockResolvedValue({ data: grant('g3', 'user', 'u9', 'viewer') });
    await options[0]?.trigger('click');

    expect(POST).toHaveBeenCalledWith('/api/v2/custos/workspaces/{ws}/grants', {
      params: { path: { ws: 'acme' } },
      body: { principal: { type: 'user', id: 'u9' }, role: 'viewer' },
    });
  });

  it('excludes principals that already have a grant from the typeahead matches', async () => {
    const wrapper = mountDialog();
    await vi.waitFor(() => expect(useShareStore().members).toHaveLength(3));
    await wrapper.vm.$nextTick();

    // u1 already holds grant g1, so searching "ada" (u1) yields no match.
    await wrapper.find('[data-member-search]').setValue('ada');
    await wrapper.vm.$nextTick();

    expect(wrapper.findAll('[data-member-option]')).toHaveLength(0);
  });

  it('emits close when the close button is clicked', async () => {
    const wrapper = mountDialog();
    await wrapper.vm.$nextTick();

    await wrapper.find('[data-action="close"]').trigger('click');

    expect(wrapper.emitted('close')).toBeTruthy();
  });

  it('copies the resolved public URL for the current path', async () => {
    setPlatformTransport(fakePlatformTransport());
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.assign(navigator, { clipboard: { writeText } });

    const wrapper = mountDialog();
    await wrapper.vm.$nextTick();

    const copyBtn = wrapper.findAll('button').find((b) => b.text().includes('Copy link'));
    await copyBtn?.trigger('click');

    await vi.waitFor(() =>
      expect(writeText).toHaveBeenCalledWith(
        `https://atlas.test${window.location.pathname}${window.location.search}`,
      ),
    );

    resetPlatformTransportForTest();
  });

  it('does nothing and does not throw when the public base is unknown', async () => {
    setPlatformTransport(fakePlatformTransport({ publicBase: () => '' }));
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.assign(navigator, { clipboard: { writeText } });

    const wrapper = mountDialog();
    await wrapper.vm.$nextTick();

    const copyBtn = wrapper.findAll('button').find((b) => b.text().includes('Copy link'));
    await expect(copyBtn?.trigger('click')).resolves.not.toThrow();

    expect(writeText).not.toHaveBeenCalled();

    resetPlatformTransportForTest();
  });

  it('surfaces the store error hint', async () => {
    GET.mockResolvedValue({ error: { hint: 'no access to grants' } });

    const wrapper = mountDialog();
    await vi.waitFor(() => expect(useShareStore().error).toBe('no access to grants'));
    await wrapper.vm.$nextTick();

    expect(wrapper.text()).toContain('no access to grants');
  });
});
