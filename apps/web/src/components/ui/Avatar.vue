<script setup lang="ts">
import { computed } from 'vue';
import Icon from '@/components/ui/Icon.vue';

const props = withDefaults(
  defineProps<{
    name?: string;
    size?: number;
    agent?: boolean;
  }>(),
  {
    name: '',
    size: 26,
    agent: false,
  },
);

const fontSize = computed(() => (props.size <= 18 ? 9 : 10));
const sparkleSize = computed(() => (props.size <= 18 ? 11 : 13));
</script>

<template>
  <span
    class="relative inline-flex items-center justify-center shrink-0 overflow-hidden select-none"
    :style="{
      width: `${size}px`,
      height: `${size}px`,
      borderRadius: 'var(--r-full)',
      backgroundColor: agent
        ? 'var(--c-agent-bg)'
        : 'color-mix(in srgb, var(--c-primary) 26%, var(--c-raised))',
      boxShadow: agent ? 'inset 0 0 0 1px var(--c-agent-border)' : '0 0 0 1.5px var(--c-raised)',
      fontFamily: 'var(--font-ui)',
      fontSize: `${fontSize}px`,
      fontWeight: 700,
      letterSpacing: '0.02em',
      color: agent ? 'var(--c-agent)' : 'var(--c-strong)',
      lineHeight: '1',
    }"
  >
    <Icon v-if="agent" name="sparkles" :size="sparkleSize" />
    <slot v-else>{{ name ? name.slice(0, 2).toUpperCase() : '?' }}</slot>
  </span>
</template>
