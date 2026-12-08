import { mount } from '@vue/test-utils';
import { describe, expect, it } from 'vitest';
import Btn, { type BtnVariant } from '@/components/ui/Btn.vue';

const VARIANTS: BtnVariant[] = ['primary', 'secondary', 'ghost', 'danger'];

function buttonOf(props: Record<string, unknown> = {}) {
  return mount(Btn, { props }).get('button');
}

describe('Btn', () => {
  it.each(VARIANTS)('%s is a chamfered control with its variant class', (variant) => {
    const button = buttonOf({ variant });

    expect(button.classes()).toContain('atl-cut-control');
    expect(button.classes()).toContain(`atl-btn--${variant}`);
    expect(button.attributes('style')).toBeUndefined();
  });

  it('defaults to the secondary variant at the control height', () => {
    expect(buttonOf().classes()).toEqual(expect.arrayContaining(['atl-btn--secondary', 'atl-btn--md']));
  });

  it('uses the large chamfer on the 44px size', () => {
    const classes = buttonOf({ size: 'lg' }).classes();

    expect(classes).toContain('atl-btn--lg');
    expect(classes).toContain('atl-cut-button-lg');
    expect(classes).not.toContain('atl-cut-control');
  });

  it('marks an icon-only button', () => {
    expect(buttonOf({ icon: true }).classes()).toContain('atl-btn--icon');
  });

  it('renders the kbd slot as a keycap area only when provided', () => {
    expect(mount(Btn).find('.atl-btn-kbds').exists()).toBe(false);

    const withKey = mount(Btn, { slots: { default: 'Save', kbd: '<span class="atl-kbd">Ctrl S</span>' } });

    expect(withKey.get('.atl-btn-kbds .atl-kbd').text()).toBe('Ctrl S');
  });

  it('emits click when enabled and stays silent when disabled', async () => {
    const enabled = mount(Btn, { props: { variant: 'primary' } });
    await enabled.get('button').trigger('click');
    expect(enabled.emitted('click')).toHaveLength(1);

    const disabled = mount(Btn, { props: { variant: 'primary', disabled: true } });
    await disabled.get('button').trigger('click');
    expect(disabled.emitted('click')).toBeUndefined();
  });
});
