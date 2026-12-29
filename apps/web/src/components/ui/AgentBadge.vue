<script setup lang="ts">
withDefaults(
  defineProps<{
    label?: string;
  }>(),
  {
    label: 'AGENT',
  },
);
</script>

<template>
  <span
    class="atl-cut-keycap atl-edge inline-flex items-center shrink-0 select-none"
    style="
      height: 18px;
      padding: 0 6px;
      background-color: var(--c-agent-bg);
      --atl-edge-color: var(--c-agent-border);
      color: var(--c-agent);
      font-family: var(--font-mono);
      font-size: var(--fs-label);
      font-weight: var(--fw-bold);
      letter-spacing: var(--ls-label);
      line-height: 1;
    "
  >
    <slot>{{ label }}</slot>
  </span>
</template>
