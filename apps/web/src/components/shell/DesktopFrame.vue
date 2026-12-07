<script setup lang="ts">
import StatusBar from '@/components/shell/StatusBar.vue';
import TitleBar from '@/components/shell/TitleBar.vue';

// The desktop chrome shared by every shell: the desk, the title bar above and
// the status bar below. The default slot holds the rail and the islands, which
// float on the desk separated by `--shell-gap` instead of hairlines.
</script>

<template>
  <div class="atl-desk">
    <TitleBar />
    <div class="atl-desk-body">
      <slot />
    </div>
    <StatusBar />
  </div>
</template>

<style scoped>
.atl-desk {
  display: flex;
  flex-direction: column;
  height: 100vh;
  overflow: hidden;
  background-color: var(--c-desk);
}

.atl-desk-body {
  display: flex;
  flex: 1;
  gap: var(--shell-gap);
  min-height: 0;
  padding: 0 var(--shell-gap);
}
</style>

<style>
/* An island is a panel floating on the desk. Chamfer comes from
   `.atl-cut-card`; the edge is a pseudo-layer so it paints above the island's
   own content backgrounds. */
.atl-island {
  position: relative;
  display: flex;
  flex-direction: column;
  min-width: 0;
  min-height: 0;
  overflow: hidden;
  background-color: var(--c-panel);
}

.atl-island::after {
  content: '';
  position: absolute;
  inset: 0;
  z-index: 1;
  pointer-events: none;
  box-shadow: inset 0 0 0 var(--bw-thin) var(--c-island-edge);
}
</style>
