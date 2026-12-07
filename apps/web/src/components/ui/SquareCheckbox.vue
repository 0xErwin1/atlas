<script setup lang="ts">
const props = withDefaults(
  defineProps<{
    modelValue: boolean;
    label: string;
    disabled?: boolean;
    tone?: 'primary' | 'success';
  }>(),
  {
    disabled: false,
    tone: 'primary',
  },
);

const emit = defineEmits<{ 'update:modelValue': [value: boolean] }>();

defineOptions({ inheritAttrs: false });

function onChange(event: Event): void {
  if (!(event.target instanceof HTMLInputElement)) return;

  const requested = event.target.checked;
  emit('update:modelValue', requested);
  event.target.checked = props.modelValue;
}
</script>

<template>
  <input
    v-bind="$attrs"
    type="checkbox"
    class="atl-square-checkbox atl-cut-keycap"
    :class="`atl-square-checkbox--${tone}`"
    :aria-label="label"
    :checked="modelValue"
    :disabled="disabled"
    data-square-checkbox
    @change="onChange"
  />
</template>

<style scoped>
.atl-square-checkbox {
  --atl-square-accent: var(--c-primary-fill);
  --atl-square-check: var(--c-primary-fg);

  appearance: none;
  display: inline-grid;
  place-content: center;
  width: var(--h-checkbox);
  height: var(--h-checkbox);
  flex: 0 0 auto;
  margin: 0;
  padding: 0;
  border: none;
  box-shadow: inset 0 0 0 var(--bw-thin) var(--c-line-2);
  background: var(--c-input);
  color: var(--atl-square-check);
  cursor: pointer;
}

.atl-square-checkbox::before {
  width: 7px;
  height: 4px;
  border-bottom: 2px solid currentColor;
  border-left: 2px solid currentColor;
  content: '';
  transform: rotate(-45deg) scale(0);
  transform-origin: center;
}

.atl-square-checkbox:checked {
  box-shadow: none;
  background: var(--atl-square-accent);
}

.atl-square-checkbox:checked::before {
  transform: rotate(-45deg) scale(1);
}

.atl-square-checkbox:focus-visible {
  outline: none;
  box-shadow: var(--shadow-ring);
}

.atl-square-checkbox:disabled {
  opacity: var(--opacity-disabled);
  cursor: not-allowed;
}

.atl-square-checkbox--success {
  --atl-square-accent: var(--c-success);
  --atl-square-check: var(--c-background);
}
</style>
