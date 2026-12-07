<script setup lang="ts">
import { computed } from 'vue';
import Icon from '@/components/ui/Icon.vue';

const props = withDefaults(
  defineProps<{
    expanded: boolean;
    expandable?: boolean;
  }>(),
  {
    expandable: true,
  },
);

const emit = defineEmits<{ toggle: [] }>();

// Fall-through attrs (data hooks, height/`--erow-actions-basis` overrides) land
// on the row element rather than being dropped, because this component renders
// the row and its panel as sibling roots.
defineOptions({ inheritAttrs: false });

const clickable = computed(() => props.expandable);

function onRowClick(): void {
  if (clickable.value) emit('toggle');
}
</script>

<template>
  <div
    v-bind="$attrs"
    class="atl-erow"
    :class="{ 'atl-erow--clickable': clickable, 'atl-erow--expanded': expanded }"
    data-row
    @click="onRowClick"
  >
    <slot name="summary" />

    <div class="atl-erow-actions" @click.stop>
      <button
        v-if="clickable"
        type="button"
        class="atl-rowact"
        data-action="manage"
        @click="emit('toggle')"
      >
        <Icon name="sliders-horizontal" :size="13" />
        Manage
        <Icon :name="expanded ? 'chevron-up' : 'chevron-down'" :size="13" />
      </button>
      <slot name="actions" />
    </div>
  </div>

  <div v-if="expanded" class="atl-erow-panel" data-row-panel>
    <slot name="panel" />
  </div>
</template>

<style scoped>
.atl-erow {
  display: flex;
  align-items: center;
  position: relative;
  min-height: 36px;
  padding: 0 12px;
  border-bottom: 1px solid var(--c-row-divider);
  transition: background 0.1s;
}

.atl-erow--clickable {
  cursor: pointer;
}

.atl-erow:hover {
  background: var(--c-hover);
}

/* An open row takes the row wash and a 2px accent bar; its panel continues the wash. */
.atl-erow--expanded,
.atl-erow--expanded:hover {
  background: var(--c-wash-row);
  border-bottom-color: transparent;
}

.atl-erow--expanded::before {
  content: '';
  position: absolute;
  top: 0;
  bottom: 0;
  left: 0;
  width: var(--bw-emphasis);
  background: var(--c-primary);
}

.atl-erow-actions {
  flex: 0 0 var(--erow-actions-basis, auto);
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 6px;
}

.atl-rowact {
  display: inline-flex;
  align-items: center;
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

.atl-rowact:hover {
  background: var(--c-secondary-hover);
}

.atl-erow-panel {
  border-bottom: 1px solid var(--c-border);
  background: var(--c-wash-row);
  padding: 12px 40px;
}
</style>
