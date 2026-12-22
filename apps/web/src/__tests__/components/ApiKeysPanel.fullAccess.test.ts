import { flushPromises, mount } from '@vue/test-utils';
import { createPinia, setActivePinia } from 'pinia';
import { beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@/api/wrapper', () => ({
  wrappedClient: { GET: vi.fn(), POST: vi.fn(), PATCH: vi.fn(), DELETE: vi.fn() },
}));

import { wrappedClient } from '@/api/wrapper';
import ApiKeysPanel from '@/components/settings/ApiKeysPanel.vue';
import ScopeGrid from '@/components/settings/ScopeGrid.vue';
import { type ApiKeyDto, type ApiKeyScope, useApiKeysStore } from '@/stores/apiKeys';
import { useWorkspaceStore } from '@/stores/workspace';

function catalog(): ApiKeyScope[] {
  const grid = mount(ScopeGrid, { props: { modelValue: [] } });
  return grid.findAll('[data-scope]').map((c) => c.attributes('data-scope') as ApiKeyScope);
}

async function mountExpanded(over: Partial<ApiKeyDto>) {
  const keys = useApiKeysStore();
  const ws = useWorkspaceStore();
  const loadKeys = vi.spyOn(keys, 'loadKeys').mockResolvedValue();
  vi.spyOn(ws, 'loadAdminWorkspaces').mockResolvedValue();
  vi.spyOn(keys, 'loadKeyGrants').mockResolvedValue([]);
  keys.keys = [
    { id: 'key-1', name: 'ci', type: 'agent', is_global: false, scopes: [], ...over } as ApiKeyDto,
  ];

  const wrapper = mount(ApiKeysPanel, { global: { stubs: { ConfirmDialog: true } } });
  (wrapper.vm as unknown as { toggleExpand: (id: string) => void }).toggleExpand('key-1');
  await flushPromises();
  loadKeys.mockClear();

  const fullAccess = () => wrapper.find('[aria-label="Full access"]');
  return { wrapper, keys, loadKeys, fullAccess };
}

describe('ApiKeysPanel full access', () => {
  beforeEach(() => {
    setActivePinia(createPinia());
    vi.clearAllMocks();
  });

  it('turns on with one PATCH carrying global reach and every scope', async () => {
    const all = catalog();
    vi.mocked(wrappedClient.PATCH).mockResolvedValue({ data: { is_global: true, scopes: all } } as never);
    const { wrapper, loadKeys, fullAccess } = await mountExpanded({});
    expect(fullAccess().attributes('aria-checked')).toBe('false');

    await fullAccess().trigger('click');
    await flushPromises();

    expect(wrappedClient.PATCH).toHaveBeenCalledTimes(1);
    expect(vi.mocked(wrappedClient.PATCH).mock.calls[0]?.[1]).toMatchObject({
      body: { is_global: true, scopes: all },
    });
    expect(loadKeys).not.toHaveBeenCalled();
    expect(fullAccess().attributes('aria-checked')).toBe('true');
    expect(wrapper.findComponent(ScopeGrid).props('modelValue')).toEqual(all);
  });

  it('reads on only when the key is global and holds every scope', async () => {
    const all = catalog();
    const cases = [
      { is_global: true, scopes: all, checked: 'true' },
      { is_global: false, scopes: all, checked: 'false' },
      { is_global: true, scopes: all.slice(1), checked: 'false' },
    ];

    for (const { checked, ...over } of cases) {
      setActivePinia(createPinia());
      const { fullAccess } = await mountExpanded(over);
      expect(fullAccess().attributes('aria-checked')).toBe(checked);
    }
  });

  it('turns off by clearing global reach only, keeping the scopes', async () => {
    const all = catalog();
    const { keys, fullAccess } = await mountExpanded({ is_global: true, scopes: all });
    const setGlobal = vi.spyOn(keys, 'setKeyGlobal').mockResolvedValue(true);

    await fullAccess().trigger('click');
    await flushPromises();

    expect(setGlobal.mock.calls).toEqual([['key-1', false]]);
    expect(wrappedClient.PATCH).not.toHaveBeenCalled();
    expect(keys.keys[0]?.scopes).toEqual(all);
  });
});
