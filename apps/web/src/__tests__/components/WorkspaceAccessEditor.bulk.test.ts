import { mount } from '@vue/test-utils';
import { describe, expect, it } from 'vitest';
import WorkspaceAccessEditor from '@/components/settings/WorkspaceAccessEditor.vue';
import Btn from '@/components/ui/Btn.vue';
import Dropdown from '@/components/ui/Dropdown.vue';

function mountEditor() {
  return mount(WorkspaceAccessEditor, {
    props: {
      workspaces: [
        { slug: 'acme', name: 'Acme' },
        { slug: 'beta', name: 'Beta' },
        { slug: 'gamma', name: 'Gamma' },
      ],
      roles: {},
      options: [
        { value: 'viewer', label: 'Viewer' },
        { value: 'editor', label: 'Editor' },
      ],
    },
  });
}

type Editor = ReturnType<typeof mountEditor>;

const rowBoxes = (w: Editor) => w.findAll<HTMLInputElement>('[data-wsa-row] input[type="checkbox"]');
const selectAll = (w: Editor) => w.find<HTMLInputElement>('input[data-wsa-select-all]');
const applyButton = (w: Editor) => w.findComponent(Btn).find('button');
const bulkRole = (w: Editor) => w.find('[data-wsa-bulk-role]').findComponent(Dropdown);

async function pickBulkRole(w: Editor, role: string): Promise<void> {
  bulkRole(w).vm.$emit('update:modelValue', role);
  await w.vm.$nextTick();
}

describe('WorkspaceAccessEditor bulk apply', () => {
  it('emits assignMany with the selected slugs and role, then clears the selection', async () => {
    const wrapper = mountEditor();

    await rowBoxes(wrapper)[2]?.setValue(true);
    await rowBoxes(wrapper)[0]?.setValue(true);
    await pickBulkRole(wrapper, 'editor');
    expect(applyButton(wrapper).text()).toBe('Apply to 2');

    await applyButton(wrapper).trigger('click');

    expect(wrapper.emitted('assignMany')).toEqual([[['acme', 'gamma'], 'editor']]);
    expect(wrapper.emitted('assign')).toBeUndefined();
    expect(rowBoxes(wrapper).map((b) => b.element.checked)).toEqual([false, false, false]);
    expect(applyButton(wrapper).attributes('disabled')).toBeDefined();
  });

  it('selects and unselects every workspace with select-all', async () => {
    const wrapper = mountEditor();

    await selectAll(wrapper).setValue(true);
    expect(rowBoxes(wrapper).map((b) => b.element.checked)).toEqual([true, true, true]);
    expect(applyButton(wrapper).text()).toBe('Apply to 3');

    await selectAll(wrapper).setValue(false);
    expect(rowBoxes(wrapper).map((b) => b.element.checked)).toEqual([false, false, false]);
  });

  it('keeps Apply disabled with no selection and offers only assignable roles', async () => {
    const wrapper = mountEditor();
    await pickBulkRole(wrapper, 'viewer');

    expect(applyButton(wrapper).attributes('disabled')).toBeDefined();
    expect(
      bulkRole(wrapper)
        .props('options')
        .map((o: { value: string }) => o.value),
    ).toEqual(['viewer', 'editor']);

    await applyButton(wrapper).trigger('click');
    expect(wrapper.emitted('assignMany')).toBeUndefined();
  });
});
