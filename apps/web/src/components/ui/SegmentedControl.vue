<script setup lang="ts">
import Icon from '@/components/ui/Icon.vue';

export interface SegmentedOption {
  value: string;
  label: string;
  icon?: string;
}

defineProps<{
  modelValue: string;
  options: SegmentedOption[];
}>();

defineEmits<{
  'update:modelValue': [value: string];
}>();
</script>

<template>
  <div class="atl-seg atl-cut-control">
    <button
      v-for="option in options"
      :key="option.value"
      type="button"
      class="atl-seg-opt"
      :class="{ on: modelValue === option.value }"
      @click="$emit('update:modelValue', option.value)"
    >
      <Icon v-if="option.icon" :name="option.icon" :size="13" />{{ option.label }}
    </button>
  </div>
</template>

<style scoped>
/* The global `.atl-seg` in theme/base.css is the editor-toolbar variant; these
   scoped rules deliberately re-specify it for the settings variant and pair it
   with `.atl-seg-opt`, which exists nowhere else. Every property this variant
   needs is declared here so the component never inherits from that global rule. */
.atl-seg {
  display: inline-flex;
  align-items: center;
  background: var(--c-input);
  box-shadow: inset 0 0 0 var(--bw-thin) var(--c-line-2);
  padding: 2px;
  gap: 2px;
}

.atl-seg-opt {
  display: flex;
  align-items: center;
  gap: 6px;
  justify-content: center;
  height: var(--h-segment);
  min-width: 28px;
  padding: 0 10px;
  border: none;
  background: transparent;
  cursor: pointer;
  font-size: var(--fs-xs);
  font-weight: var(--fw-medium);
  color: var(--c-muted);
}

.atl-seg-opt:hover {
  background: var(--c-hover);
  color: var(--c-strong);
}

.atl-seg-opt.on {
  color: var(--c-strong);
  background: var(--c-raised);
}
</style>
