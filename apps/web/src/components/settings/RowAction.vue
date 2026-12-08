<script setup lang="ts">
withDefaults(
  defineProps<{
    tone?: 'default' | 'danger';
    /** Square icon-only variant (no label). */
    iconOnly?: boolean;
    disabled?: boolean;
    title?: string;
    type?: 'button' | 'submit' | 'reset';
  }>(),
  {
    tone: 'default',
    iconOnly: false,
    disabled: false,
    title: undefined,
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
    :title="title"
    :disabled="disabled"
    class="atl-rowact"
    :class="{ 'atl-rowact--icon': iconOnly, 'atl-rowact--danger': tone === 'danger' }"
    @click="!disabled && $emit('click', $event)"
  >
    <slot />
  </button>
</template>

<style scoped>
.atl-rowact {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 5px;
  height: var(--h-compact);
  padding: 0 9px;
  border: none;
  background: var(--c-secondary);
  clip-path: polygon(6px 0, 100% 0, 100% calc(100% - 6px), calc(100% - 6px) 100%, 0 100%, 0 6px);
  color: var(--c-strong);
  cursor: pointer;
  font-size: var(--fs-xs);
  font-weight: var(--fw-medium);
}

.atl-rowact--icon {
  width: var(--h-compact);
  padding: 0;
}

.atl-rowact:hover:enabled {
  background: var(--c-secondary-hover);
}

.atl-rowact:disabled {
  opacity: var(--opacity-disabled);
  cursor: not-allowed;
}

.atl-rowact--danger {
  color: var(--c-danger);
}

.atl-rowact--danger:hover:enabled {
  background: color-mix(in srgb, var(--c-danger) 14%, transparent);
}
</style>
