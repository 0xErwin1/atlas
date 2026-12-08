import { mount } from '@vue/test-utils';
import { createPinia, setActivePinia } from 'pinia';
import { beforeEach, describe, expect, it } from 'vitest';
import TitleBar from '@/components/shell/TitleBar.vue';
import { useUiStore } from '@/stores/ui';

describe('TitleBar', () => {
  beforeEach(() => {
    setActivePinia(createPinia());
  });

  it('opens the command palette through the shared store action', async () => {
    const ui = useUiStore();
    const wrapper = mount(TitleBar, { global: { stubs: { Icon: true } } });
    const button = wrapper.get('button');

    expect(button.attributes('aria-label')).toBe('Search documents, tasks, or jump to…');
    expect(ui.paletteOpen).toBe(false);

    await button.trigger('click');

    expect(ui.paletteOpen).toBe(true);
  });

  it('shows the palette shortcut as a keycap', () => {
    const wrapper = mount(TitleBar, { global: { stubs: { Icon: true } } });

    expect(wrapper.get('kbd').text()).toMatch(/K$/);
  });
});
