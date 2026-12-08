<script setup lang="ts">
import { computed } from 'vue';
import Icon from '@/components/ui/Icon.vue';

const props = withDefaults(
  defineProps<{
    label: string;
    icon?: string;
    depth?: number;
    depthStep?: number;
    active?: boolean;
    chevron?: boolean;
    open?: boolean;
    muted?: boolean;
    pending?: boolean;
    lock?: boolean;
    right?: string | null;
    disabled?: boolean;
    /** Tree row height (26px) instead of the standard row height (28px). */
    dense?: boolean;
    /** Overrides the icon color; when unset the icon follows the active/muted default. */
    iconColor?: string;
    /** Show a kebab (⋯) button on hover that emits `menu` to open a context menu. */
    menu?: boolean;
    menuIcon?: string;
    menuLabel?: string;
    menuAlwaysVisible?: boolean;
  }>(),
  {
    icon: '',
    depth: 0,
    depthStep: 16,
    active: false,
    chevron: false,
    open: false,
    muted: false,
    pending: false,
    lock: false,
    right: null,
    disabled: false,
    dense: false,
    iconColor: undefined,
    menu: false,
    menuIcon: 'more-horizontal',
    menuLabel: 'More actions',
    menuAlwaysVisible: false,
  },
);

defineEmits<{
  click: [event: MouseEvent];
  menu: [event: MouseEvent];
}>();

const paddingLeft = computed(() => `${8 + props.depth * props.depthStep}px`);

const labelColor = computed(() => (props.muted || props.pending ? 'var(--c-muted)' : 'var(--c-foreground)'));

const iconColor = computed(() => props.iconColor ?? (props.active ? 'var(--c-primary)' : 'var(--c-muted)'));
</script>

<template>
  <div class="atl-row-wrap">
  <button
    type="button"
    class="atl-row atl-row-main flex items-center w-full text-left"
    :class="{ on: active }"
    :disabled="disabled"
    :aria-current="active ? 'true' : undefined"
    :style="`
      gap: 6px;
      height: var(${dense ? '--h-tree-row' : '--h-row'});
      padding-left: ${paddingLeft};
      padding-right: 8px;
      border: none;
      cursor: ${disabled ? 'default' : 'pointer'};
      color: ${active ? 'var(--c-strong)' : labelColor};
      font-size: var(--fs-base);
      font-weight: var(--fw-medium);
      user-select: none;
    `"
    @click="$emit('click', $event)"
  >
    <span
      v-if="chevron"
      class="flex items-center justify-center shrink-0"
      style="width: 12px; color: var(--c-muted);"
    >
      <Icon :name="open ? 'chevron-down' : 'chevron-right'" :size="12" />
    </span>
    <span v-else style="width: 12px; flex-shrink: 0;" />

    <Icon
      v-if="icon"
      :name="icon"
      :size="13"
      :style="`color: ${iconColor}; flex-shrink: 0;`"
    />

    <span
      class="flex-1 truncate"
      :title="label"
      :style="`text-decoration: ${pending ? 'line-through' : 'none'};`"
    >
      {{ label }}
    </span>

    <span
      v-if="pending"
      title="Broken link · pending note"
      style="width: 6px; height: 6px; background: var(--c-danger); flex-shrink: 0;"
      aria-hidden="true"
    />

    <Icon
      v-if="lock"
      name="lock"
      :size="11"
      style="color: var(--c-muted); flex-shrink: 0;"
    />

    <span
      v-if="right != null"
      class="shrink-0"
      style="font-family: var(--font-mono); font-size: var(--fs-label); color: var(--c-muted);"
    >
      {{ right }}
    </span>
  </button>

    <button
      v-if="menu && !disabled"
      type="button"
      class="atl-row-kebab"
      :class="{ 'always-visible': menuAlwaysVisible }"
      :title="menuLabel"
      :aria-label="menuLabel"
      @click.stop="$emit('menu', $event)"
    >
      <Icon :name="menuIcon" :size="14" />
    </button>
  </div>
</template>

<style scoped>
.atl-row-wrap {
  position: relative;
}

/* Selected: 2px accent bar on the left edge over the item wash. */
.atl-row-main {
  position: relative;
}

.atl-row-main.on {
  background: var(--c-wash-item);
}

.atl-row-main.on::after {
  content: '';
  position: absolute;
  top: 0;
  bottom: 0;
  left: 0;
  width: var(--bw-emphasis);
  background: var(--c-primary);
  pointer-events: none;
}

.atl-row-kebab {
  position: absolute;
  right: 6px;
  top: 50%;
  transform: translateY(-50%);
  display: flex;
  align-items: center;
  justify-content: center;
  width: 18px;
  height: 18px;
  padding: 0;
  border: none;
  background: var(--c-panel);
  color: var(--c-muted);
  cursor: pointer;
  opacity: 0;
}

.atl-row-wrap:hover .atl-row-kebab {
  opacity: 1;
}

.atl-row-wrap:focus-within .atl-row-kebab {
  opacity: 1;
}

.atl-row-kebab.always-visible {
  opacity: 1;
}

.atl-row-kebab:hover {
  background: var(--c-raised);
  color: var(--c-strong);
}
</style>
