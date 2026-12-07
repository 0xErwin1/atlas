import { mount } from '@vue/test-utils';
import { describe, expect, it } from 'vitest';
import SectionLabel from '@/components/ui/SectionLabel.vue';

describe('SectionLabel', () => {
  it('pads 10px by default', () => {
    expect(mount(SectionLabel, { slots: { default: 'Spaces' } }).attributes('style')).toContain(
      'padding: 10px 10px 4px',
    );
  });

  it('insets to the Bolt sidebar padding', () => {
    const wrapper = mount(SectionLabel, { props: { inset: true }, slots: { default: 'Spaces' } });

    expect(wrapper.attributes('style')).toContain('padding: 14px 16px 6px');
  });

  it('drops the side padding when flush', () => {
    const wrapper = mount(SectionLabel, { props: { flush: true }, slots: { default: 'Match in' } });

    expect(wrapper.attributes('style')).toContain('padding: 10px 0px 4px');
  });
});
