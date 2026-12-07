import { mount } from '@vue/test-utils';
import { describe, expect, it } from 'vitest';
import Kbd from '@/components/ui/Kbd.vue';

describe('Kbd', () => {
  it('renders as the chamfered mono keycap', () => {
    const wrapper = mount(Kbd, { props: { label: '↵' } });

    expect(wrapper.element.tagName).toBe('KBD');
    expect(wrapper.classes()).toContain('atl-kbd');
    expect(wrapper.text()).toBe('↵');
  });

  it('prefers slot content over the label', () => {
    expect(mount(Kbd, { props: { label: 'x' }, slots: { default: 'Esc' } }).text()).toBe('Esc');
  });
});
