<script setup lang="ts">
import { computed, ref } from 'vue';
import { useRouter } from 'vue-router';
import NewViewDialog from '@/components/tareas/NewViewDialog.vue';
import Icon from '@/components/ui/Icon.vue';
import Popover from '@/components/ui/Popover.vue';
import { BOARD_VIEWS, type BoardViewOption, DEFAULT_BOARD_VIEW } from '@/lib/boardViews';
import { useBoardsStore } from '@/stores/boards';
import { type TaskViewFiltersDto, useTaskViewsStore } from '@/stores/taskViews';
import { useUiStore } from '@/stores/ui';
import { useUiStateStore } from '@/stores/uiState';
import { useWorkspaceStore } from '@/stores/workspace';

/**
 * Board view switcher (Board · List · Table · Calendar · Timeline). Picking one
 * sets the active layout on the ui store, which the Tasks view renders. The
 * floating surface and its open/dismiss behavior come from the shared Popover.
 */

const router = useRouter();
const ui = useUiStore();
const uiState = useUiStateStore();
const taskViews = useTaskViewsStore();
const workspace = useWorkspaceStore();
const boards = useBoardsStore();

const activeId = computed(() => ui.taskView);
const activeView = computed(() => BOARD_VIEWS.find((v) => v.id === activeId.value) ?? DEFAULT_BOARD_VIEW);

function activeLabel(): string {
  return activeView.value.label;
}

function pick(view: BoardViewOption): void {
  ui.setTaskView(view.id);

  const boardId = boards.board?.id;
  if (boardId !== undefined) uiState.setBoardView(boardId, view.id);
}

const dialogOpen = ref(false);

function newView(): void {
  dialogOpen.value = true;
}

async function onSubmitView(payload: { name: string; filters: TaskViewFiltersDto }): Promise<void> {
  dialogOpen.value = false;
  const ws = workspace.activeWorkspaceSlug;
  if (ws === null) return;

  const created = await taskViews.create(ws, payload);
  if (created !== null) {
    void router.push({ name: 'task-view', params: { viewId: created.id } });
  } else if (taskViews.error) {
    ui.showBanner(taskViews.error, 'error');
  }
}
</script>

<template>
  <Popover placement="bottom-start" width="210px">
    <template #trigger="{ open, toggle }">
      <button
        type="button"
        class="atl-gbtn"
        :title="`View: ${activeLabel()}`"
        aria-haspopup="menu"
        :aria-expanded="open"
        @click="toggle"
      >
        <Icon :name="activeView.icon" :size="14" />
        {{ activeLabel() }}
      </button>
    </template>

    <template #default="{ close }">
      <div style="padding: 5px 0;">
        <div
          style="
            font-size: var(--fs-label);
            font-weight: var(--fw-label);
            letter-spacing: var(--ls-label);
            font-stretch: var(--stretch-display);
  text-transform: uppercase;
            color: var(--c-muted);
            padding: 4px 12px 5px;
          "
        >
          View as
        </div>

        <div
          v-for="view in BOARD_VIEWS"
          :key="view.id"
          class="atl-vmi"
          :class="{ on: view.id === activeId }"
          role="menuitem"
          @click="pick(view), close()"
        >
          <Icon
            :name="view.icon"
            :size="14"
            :style="{ color: view.id === activeId ? 'var(--c-primary)' : 'var(--c-muted)', flex: '0 0 auto' }"
          />
          <span style="flex: 1;">{{ view.label }}</span>
          <Icon
            v-if="view.id === activeId"
            name="check"
            :size="13"
            style="color: var(--c-primary); flex: 0 0 auto;"
          />
        </div>

        <div aria-hidden="true" style="height: 1px; background: var(--c-border); margin: 5px 0;" />

        <div class="atl-vmi" role="menuitem" @click="newView(), close()">
          <Icon name="plus" :size="14" style="color: var(--c-muted); flex: 0 0 auto;" />
          <span style="flex: 1;">New view</span>
        </div>
      </div>
    </template>
  </Popover>

  <NewViewDialog
    :open="dialogOpen"
    :initial="null"
    @submit="onSubmitView"
    @cancel="dialogOpen = false"
  />
</template>
