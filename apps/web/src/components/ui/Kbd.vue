<script setup lang="ts">
defineProps<{
  label?: string;
}>();
</script>

<template>
  <kbd class="atl-kbd select-none"><slot>{{ label }}</slot></kbd>
</template>
