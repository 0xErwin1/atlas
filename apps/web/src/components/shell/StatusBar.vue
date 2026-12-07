<script setup lang="ts">
import { computed } from 'vue';
import LiveConnectionStatus from '@/components/shell/LiveConnectionStatus.vue';
import Icon from '@/components/ui/Icon.vue';
import { useWorkspaceStore } from '@/stores/workspace';

// Chips are built only from data the app already holds globally. Save/sync
// freshness is per open note (see the note view), so it has no chip here.
const workspace = useWorkspaceStore();

const workspaceName = computed(() => {
  const active = workspace.workspaces.find((w) => w.slug === workspace.activeWorkspaceSlug);
  return active?.name ?? workspace.activeWorkspaceSlug ?? '';
});
</script>

<template>
  <footer class="atl-statusbar" aria-label="Status">
    <span v-if="workspaceName !== ''" class="atl-chip atl-chip-accent atl-cut-control">
      <Icon name="layers" :size="13" />
      {{ workspaceName }}
    </span>
    <LiveConnectionStatus v-if="workspace.activeWorkspaceSlug" :ws="workspace.activeWorkspaceSlug" variant="chip" />
  </footer>
</template>

<style scoped>
.atl-statusbar {
  display: flex;
  flex: 0 0 var(--shell-statusbar);
  align-items: center;
  gap: var(--shell-gap);
  height: var(--shell-statusbar);
  padding: 0 var(--shell-gap);
}

.atl-chip {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  height: var(--shell-status-chip);
  padding: 0 10px;
  background: color-mix(in srgb, var(--c-panel) 85%, transparent);
  color: var(--c-foreground);
  font-size: var(--fs-xs);
  white-space: nowrap;
}

.atl-chip > svg {
  color: var(--c-muted);
}

.atl-chip-accent {
  background: var(--c-wash-item);
  color: var(--c-strong);
}

.atl-chip-accent > svg {
  color: var(--c-primary);
}
</style>
