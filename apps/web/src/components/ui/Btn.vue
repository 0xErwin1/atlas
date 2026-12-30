<script setup lang="ts">
export type BtnVariant = 'primary' | 'secondary' | 'ghost' | 'danger';
export type BtnSize = 'sm' | 'md' | 'lg';

withDefaults(
  defineProps<{
    variant?: BtnVariant;
    /** `sm` is the 24px compact button, `lg` the 44px call to action. */
    size?: BtnSize;
    /** Square icon-only button: the slot holds a single icon. */
    icon?: boolean;
    disabled?: boolean;
    type?: 'button' | 'submit' | 'reset';
  }>(),
  {
    variant: 'secondary',
    size: 'md',
    icon: false,
    disabled: false,
    type: 'button',
  },
);

defineEmits<{
  click: [event: MouseEvent];
}>();
</script>

<template>
  <button
    :type="type"
    :disabled="disabled"
    class="atl-btn"
    :class="[
      `atl-btn--${variant}`,
      `atl-btn--${size}`,
      size === 'lg' ? 'atl-cut-button-lg' : 'atl-cut-control',
      'atl-edge-focus',
      { 'atl-btn--icon': icon },
    ]"
    @click="!disabled && $emit('click', $event)"
  >
    <slot />
    <!-- Key hint shown inside the button, as a mono keycap. -->
    <span v-if="$slots.kbd" class="atl-btn-kbds"><slot name="kbd" /></span>
  </button>
</template>

<style scoped>
.atl-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
  gap: 8px;
  height: var(--h-button);
  padding: 0 12px;
  border: none;
  background-color: var(--c-secondary);
  color: var(--c-strong);
  font-family: var(--font-ui);
  font-size: var(--fs-sm);
  font-weight: var(--fw-medium);
  line-height: 1;
  white-space: nowrap;
  cursor: pointer;
  user-select: none;
  transition: background-color 0.1s;
}

.atl-btn:hover {
  background-color: var(--c-secondary-hover);
}

.atl-btn--sm {
  height: var(--h-compact);
  padding: 0 9px;
  gap: 6px;
  font-size: var(--fs-xs);
}

.atl-btn--lg {
  height: var(--h-button-lg);
  padding: 0 18px;
  font-weight: var(--fw-semibold);
}

.atl-btn--icon {
  width: var(--h-button);
  padding: 0;
  color: var(--c-muted);
}

.atl-btn--icon.atl-btn--sm {
  width: var(--h-compact);
}

.atl-btn--icon:hover {
  color: var(--c-strong);
}

.atl-btn--primary {
  background-color: var(--c-primary-fill);
  color: var(--c-primary-fg);
  font-weight: var(--fw-semibold);
}

.atl-btn--primary:hover {
  background-color: var(--c-primary-fill-hover);
}

.atl-btn--primary:active {
  background-color: var(--c-primary-fill-active);
}

.atl-btn--ghost {
  background-color: transparent;
  color: var(--c-muted);
}

.atl-btn--ghost:hover {
  background-color: var(--c-hover);
  color: var(--c-strong);
}

.atl-btn--danger {
  background-color: var(--c-danger);
  color: var(--c-on-semantic);
  font-weight: var(--fw-semibold);
}

.atl-btn--danger:hover {
  background-color: color-mix(in srgb, var(--c-danger) 88%, var(--c-strong));
}

.atl-btn:disabled {
  opacity: var(--opacity-disabled);
  cursor: not-allowed;
}

.atl-btn-kbds {
  display: inline-flex;
  gap: 3px;
}

.atl-btn--primary .atl-btn-kbds :deep(.atl-kbd),
.atl-btn--danger .atl-btn-kbds :deep(.atl-kbd) {
  background: rgba(0, 0, 0, 0.28);
  color: rgba(255, 255, 255, 0.78);
  box-shadow: inset 0 -1px 0 rgba(255, 255, 255, 0.14);
}
</style>
