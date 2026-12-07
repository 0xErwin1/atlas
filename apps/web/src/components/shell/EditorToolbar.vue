<script setup lang="ts">
import Crumb from '@/components/ui/Crumb.vue';
import Icon from '@/components/ui/Icon.vue';
import { useUiStore } from '@/stores/ui';

const props = withDefaults(
  defineProps<{
    breadcrumbs?: string[];
    dirty?: boolean;
    /** When set, a Share button opens the share dialog for this resource. */
    shareLabel?: string;
  }>(),
  {
    breadcrumbs: () => [],
    dirty: false,
    shareLabel: '',
  },
);

const ui = useUiStore();

function openShare() {
  if (props.shareLabel !== '') ui.openShare(props.shareLabel);
}
</script>

<template>
  <div
    class="flex items-center"
    style="
      box-sizing: content-box;
      height: var(--h-toolbar);
      flex: 0 0 var(--h-toolbar);
      gap: 8px;
      padding: 3px 10px 3px 16px;
      background-color: var(--c-panel);
      border-top: 1px solid var(--c-border);
      border-bottom: 1px solid var(--c-border);
    "
  >
    <Crumb :parts="breadcrumbs" />

    <slot name="lead" />

    <div style="flex: 1;" />

    <button
      v-if="shareLabel !== ''"
      type="button"
      class="atl-gbtn"
      title="Share"
      aria-label="Share"
      @click="openShare"
    >
      <Icon name="user" :size="13" />
    </button>

    <div
      v-if="shareLabel !== '' && $slots.default"
      aria-hidden="true"
      style="width: 1px; height: 14px; background: var(--c-border);"
    />

    <slot />
  </div>
</template>
