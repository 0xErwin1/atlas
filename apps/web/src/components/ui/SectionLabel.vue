<script setup lang="ts">
withDefaults(
  defineProps<{
    /** When true, removes the left padding (used inside padded inspector panels). */
    flush?: boolean;
    /** Draws the label in the accent instead of muted (sidebar and group headings). */
    accent?: boolean;
    /** The 10px sidebar size. */
    compact?: boolean;
  }>(),
  { flush: false, accent: false, compact: false },
);
</script>

<template>
  <div
    class="atl-label select-none"
    :class="{ accent, compact }"
    :style="{ padding: flush ? '10px 0 4px' : '10px 10px 4px' }"
  >
    <slot />
  </div>
</template>
