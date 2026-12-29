<script setup lang="ts">
import { computed } from 'vue';
import Icon from '@/components/ui/Icon.vue';
import { swatchById } from '@/lib/swatches';

export type ChipTone = 'info' | 'success' | 'warning' | 'danger' | 'agent' | 'neutral';

/** A tone is one token washed into the surface, drawn on, and outlined. */
function washOf(token: string): { bg: string; color: string; border: string } {
  return {
    bg: `color-mix(in srgb, var(${token}) 14%, transparent)`,
    color: `var(${token})`,
    border: 'transparent',
  };
}

const TONE_STYLES: Record<ChipTone, { bg: string; color: string; border: string }> = {
  info: washOf('--c-info'),
  success: washOf('--c-success'),
  warning: washOf('--c-warning'),
  danger: washOf('--c-danger'),
  agent: washOf('--c-agent'),
  neutral: {
    bg: 'color-mix(in srgb, var(--c-strong) 10%, transparent)',
    color: 'var(--c-foreground)',
    border: 'transparent',
  },
};

const props = withDefaults(
  defineProps<{
    tone?: ChipTone;
    icon?: string;
    /** A user-chosen swatch id (see lib/swatches). Overrides `tone` when set. */
    color?: string;
    /** Cap the chip at its container's width and ellipsize a long label instead of
     * letting it overflow. For width-constrained hosts (task cards, table cells)
     * where a single long tag would otherwise stick out of the container. */
    truncate?: boolean;
  }>(),
  {
    tone: 'neutral',
    icon: '',
    color: '',
    truncate: false,
  },
);

// An explicit user-picked color wins over the semantic tone.
const style = computed(() => {
  if (props.color !== '') {
    const swatch = swatchById(props.color);
    return { bg: swatch.bg, color: swatch.fg, border: swatch.border };
  }
  return TONE_STYLES[props.tone];
});
</script>

<template>
  <span
    class="atl-cut-keycap inline-flex items-center shrink-0 select-none"
    :class="{ 'atl-edge': style.border !== 'transparent' }"
    :style="{
      gap: '4px',
      height: '18px',
      padding: '0 6px',
      backgroundColor: style.bg,
      '--atl-edge-color': style.border,
      color: style.color,
      fontFamily: 'var(--font-mono)',
      fontSize: 'var(--fs-label)',
      fontWeight: 'var(--fw-medium)',
      lineHeight: '1',
      whiteSpace: 'nowrap',
      ...(truncate ? { maxWidth: '100%', minWidth: '0', overflow: 'hidden' } : {}),
    }"
  >
    <Icon v-if="icon" :name="icon" :size="11" />
    <span
      v-if="truncate"
      style="overflow: hidden; text-overflow: ellipsis; white-space: nowrap; min-width: 0;"
    >
      <slot />
    </span>
    <slot v-else />
  </span>
</template>
