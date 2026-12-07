<script setup lang="ts">
import { computed, onBeforeUnmount, watch } from 'vue';
import { useRouter } from 'vue-router';
import CommandPalette, { type PaletteSelection } from '@/components/search/CommandPalette.vue';
import ShortcutsHelpDialog from '@/components/shell/ShortcutsHelpDialog.vue';
import { useCrossTabSync } from '@/composables/useCrossTabSync';
import { installKeymapListener, registerShortcut } from '@/composables/useKeymap';
import { type LocalAction, workspaceSwitchActions } from '@/composables/useSearch';
import { useWorkspaceSwitch } from '@/composables/useWorkspaceSwitch';
import type { SearchHitDto } from '@/stores/search';
import { useSearchStore } from '@/stores/search';
import { useUiStore } from '@/stores/ui';
import { useWorkspaceStore } from '@/stores/workspace';

const router = useRouter();
const workspace = useWorkspaceStore();
const searchStore = useSearchStore();
const ui = useUiStore();
const { switchTo } = useWorkspaceSwitch();

const ws = computed(() => workspace.activeWorkspaceSlug ?? '');

// App-lifetime cross-tab sync of local-only preferences (theme, editor width,
// task-view mode, label colors, known tags) via the native `storage` event.
useCrossTabSync();

// Opening the palette (from anywhere — Cmd/Ctrl+K or a toolbar button) starts
// from a clean search slate.
watch(
  () => ui.paletteOpen,
  (open) => {
    if (open) searchStore.clear();
  },
);

const staticActions: LocalAction[] = [
  { id: 'goto-notes', label: 'Go to Notes', kind: 'navigate' },
  { id: 'goto-tasks', label: 'Go to Tasks', kind: 'navigate' },
  { id: 'goto-search', label: 'Go to Search', kind: 'navigate' },
  { id: 'show-shortcuts-help', label: 'Show keyboard shortcuts', kind: 'action' },
];

const localActions = computed<LocalAction[]>(() => [
  ...staticActions,
  ...workspaceSwitchActions(workspace.workspaces, workspace.activeWorkspaceSlug),
]);

function runAction(action: LocalAction): void {
  if (action.kind === 'workspace') {
    void switchTo(action.slug);
    return;
  }

  switch (action.id) {
    case 'goto-notes':
      void router.push({ name: 'notes' });
      break;
    case 'goto-tasks':
      void router.push({ name: 'tasks' });
      break;
    case 'goto-search':
      void router.push({ name: 'search' });
      break;
    case 'show-shortcuts-help':
      ui.openShortcutsHelp();
      break;
  }
}

function jumpToHit(hit: SearchHitDto): void {
  if (hit.kind === 'task' && hit.readable_id) {
    void router.push({ name: 'task-detail', params: { readableId: hit.readable_id } });
    return;
  }
  void router.push({ name: 'notes', params: { slug: hit.id } });
}

function onSelect(selection: PaletteSelection): void {
  ui.closePalette();
  if (selection.type === 'action') {
    runAction(selection.action);
  } else {
    jumpToHit(selection.hit);
  }
}

const uninstallKeymapListener = installKeymapListener();
const unregisterPaletteShortcut = registerShortcut({
  id: 'command-palette',
  allowInText: true,
  blockInMarkdown: true,
  handler: () => {
    ui.togglePalette();
  },
});
const unregisterShortcutsHelp = registerShortcut({
  id: 'shortcuts-help',
  handler: () => {
    ui.openShortcutsHelp();
  },
});

onBeforeUnmount(() => {
  unregisterShortcutsHelp();
  unregisterPaletteShortcut();
  uninstallKeymapListener();
});
</script>

<template>
  <RouterView />
  <CommandPalette
    :ws="ws"
    :open="ui.paletteOpen"
    :actions="localActions"
    @select="onSelect"
    @close="ui.closePalette()"
  />
  <ShortcutsHelpDialog :open="ui.shortcutsHelpOpen" @close="ui.closeShortcutsHelp()" />
</template>

<style>
/* The desk: islands float on it, and so does anything the shell does not cover. */
body {
  background-color: var(--c-desk);
}
</style>
