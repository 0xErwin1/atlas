<script setup lang="ts">
/**
 * Agent presence pill: a small agent-toned label with a leading pulsing dot,
 * used to signal live agent activity (e.g. "Claude working"). The label comes
 * from the default slot.
 */
</script>

<template>
  <span
    class="atl-cut-keycap atl-edge inline-flex items-center select-none"
    :style="{
      gap: '6px',
      height: '22px',
      padding: '0 8px',
      color: 'var(--c-agent)',
      backgroundColor: 'var(--c-agent-bg)',
      '--atl-edge-color': 'var(--c-agent-border)',
      fontFamily: 'var(--font-mono)',
      fontSize: 'var(--fs-xs)',
      fontWeight: 'var(--fw-medium)',
      whiteSpace: 'nowrap',
    }"
  >
    <span
      class="atl-pulse shrink-0"
      :style="{
        width: '6px',
        height: '6px',
        clipPath: 'polygon(50% 0, 100% 50%, 50% 100%, 0 50%)',
        background: 'var(--c-agent)',
      }"
    />
    <slot />
  </span>
</template>
