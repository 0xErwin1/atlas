<script setup lang="ts">
/**
 * Controlled on/off switch with an adjacent label and help copy. The parent owns
 * the state: clicking emits `update:modelValue` with the negated value but never
 * flips anything internally, so a call site can either bind it as a plain
 * `v-model` toggle or intercept the change to run an async request or a
 * confirmation first. Extracted from the identical "Global agent" / "System
 * admin" switches that ApiKeysPanel and UsersPanel used to hand-roll.
 */
withDefaults(
  defineProps<{
    modelValue: boolean;
    label: string;
    copy?: string;
    disabled?: boolean;
  }>(),
  {
    copy: '',
    disabled: false,
  },
);

const emit = defineEmits<{ 'update:modelValue': [value: boolean] }>();

defineOptions({ inheritAttrs: false });

function onClick(current: boolean, disabled: boolean): void {
  if (disabled) return;
  emit('update:modelValue', !current);
}
</script>

<template>
  <div class="atl-switch-row">
    <button
      v-bind="$attrs"
      type="button"
      role="switch"
      class="atl-switch atl-cut-keycap"
      :class="{ 'atl-switch--on': modelValue }"
      :aria-checked="modelValue"
      :disabled="disabled"
      data-switch
      @click="onClick(modelValue, disabled)"
    >
      <span class="atl-switch-knob" />
    </button>
    <div class="atl-switch-copy">
      <div class="atl-switch-label">{{ label }}</div>
      <div v-if="copy" class="atl-switch-help">{{ copy }}</div>
    </div>
  </div>
</template>

<style scoped>
.atl-switch-row {
  display: flex;
  align-items: flex-start;
  gap: 10px;
}

.atl-switch {
  flex: 0 0 auto;
  position: relative;
  width: 32px;
  height: 16px;
  margin-top: 1px;
  padding: 0;
  border: none;
  box-shadow: inset 0 0 0 var(--bw-thin) var(--c-line-2);
  background: var(--c-input);
  cursor: pointer;
  transition: background 0.15s;
}

.atl-switch--on {
  background: var(--c-primary-fill);
  box-shadow: none;
}

.atl-switch:disabled {
  opacity: var(--opacity-disabled);
  cursor: not-allowed;
}

.atl-switch-knob {
  position: absolute;
  top: 3px;
  left: 3px;
  width: 10px;
  height: 10px;
  background: var(--c-muted);
  transition: left 0.15s;
}

.atl-switch--on .atl-switch-knob {
  left: 19px;
  background: var(--c-primary-fg);
}

.atl-switch-copy {
  min-width: 0;
}

.atl-switch-label {
  font-size: var(--fs-base);
  font-weight: var(--fw-semibold);
  color: var(--c-strong);
}

.atl-switch-help {
  font-size: var(--fs-sm);
  color: var(--c-muted);
  line-height: 1.45;
  margin-top: 2px;
  max-width: 440px;
}
</style>
