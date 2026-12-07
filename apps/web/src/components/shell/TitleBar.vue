<script setup lang="ts">
import Icon from '@/components/ui/Icon.vue';
import Kbd from '@/components/ui/Kbd.vue';
import { formatShortcut } from '@/lib/keymap';
import { useUiStore } from '@/stores/ui';

// The desk-level command search. It is the palette's trigger, not a second
// search: opening goes through the same store action as the keyboard shortcut.
const ui = useUiStore();
const label = 'Search documents, tasks, or jump to…';
const shortcut = formatShortcut('command-palette');
</script>

<template>
  <header class="atl-titlebar">
    <button
      type="button"
      class="atl-cmd atl-cut-control"
      :aria-label="label"
      :title="`Command palette ${shortcut}`"
      @click="ui.openPalette()"
    >
      <Icon name="search" :size="14" />
      <span class="atl-cmd-text">{{ label }}</span>
      <Kbd v-if="shortcut !== ''" :label="shortcut" />
    </button>
  </header>
</template>

<style scoped>
.atl-titlebar {
  display: flex;
  flex: 0 0 var(--shell-titlebar);
  align-items: center;
  justify-content: center;
  height: var(--shell-titlebar);
}

.atl-cmd {
  display: flex;
  align-items: center;
  gap: 9px;
  width: 420px;
  max-width: 60vw;
  height: var(--h-input);
  padding: 0 8px 0 10px;
  border: none;
  background: color-mix(in srgb, var(--c-panel) 85%, transparent);
  box-shadow: inset 0 0 0 var(--bw-thin) var(--c-line-2);
  color: var(--c-muted);
  cursor: pointer;
  font-size: var(--fs-sm);
  text-align: left;
}

.atl-cmd:hover {
  color: var(--c-foreground);
}

.atl-cmd:focus-visible {
  box-shadow: var(--shadow-ring);
}

.atl-cmd-text {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
</style>
