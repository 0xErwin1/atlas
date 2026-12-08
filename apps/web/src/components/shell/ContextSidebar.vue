<script setup lang="ts">
import { onBeforeUnmount, ref } from 'vue';
import WorkspaceSwitcher from '@/components/shell/WorkspaceSwitcher.vue';

const SIDEBAR_MIN = 218;
const SIDEBAR_DEFAULT = 290;
const SIDEBAR_MAX = 480;
const SIDEBAR_STEP = 16;

const sidebarWidth = ref(SIDEBAR_DEFAULT);

let activePointerId: number | null = null;
let startX = 0;
let startWidth = SIDEBAR_DEFAULT;
let previousCursor = '';
let previousUserSelect = '';

function clampWidth(width: number): number {
  return Math.min(SIDEBAR_MAX, Math.max(SIDEBAR_MIN, width));
}

function finishResize(): void {
  if (activePointerId === null) return;

  activePointerId = null;
  window.removeEventListener('pointermove', onPointerMove);
  window.removeEventListener('pointerup', finishResize);
  window.removeEventListener('pointercancel', finishResize);
  window.removeEventListener('blur', finishResize);
  document.body.style.cursor = previousCursor;
  document.body.style.userSelect = previousUserSelect;
}

function onPointerMove(event: PointerEvent): void {
  if (event.pointerId !== activePointerId) return;

  sidebarWidth.value = clampWidth(startWidth + event.clientX - startX);
}

function onPointerDown(event: PointerEvent): void {
  if (event.button !== 0 || activePointerId !== null) return;

  activePointerId = event.pointerId;
  startX = event.clientX;
  startWidth = sidebarWidth.value;
  previousCursor = document.body.style.cursor;
  previousUserSelect = document.body.style.userSelect;
  document.body.style.cursor = 'col-resize';
  document.body.style.userSelect = 'none';
  window.addEventListener('pointermove', onPointerMove);
  window.addEventListener('pointerup', finishResize);
  window.addEventListener('pointercancel', finishResize);
  window.addEventListener('blur', finishResize);
}

function onSeparatorKeydown(event: KeyboardEvent): void {
  const nextWidth = {
    ArrowLeft: sidebarWidth.value - SIDEBAR_STEP,
    ArrowDown: sidebarWidth.value - SIDEBAR_STEP,
    ArrowRight: sidebarWidth.value + SIDEBAR_STEP,
    ArrowUp: sidebarWidth.value + SIDEBAR_STEP,
    Home: SIDEBAR_MIN,
    End: SIDEBAR_MAX,
  }[event.key];

  if (nextWidth === undefined) return;

  event.preventDefault();
  sidebarWidth.value = clampWidth(nextWidth);
}

onBeforeUnmount(finishResize);
</script>

<template>
  <!-- The island is clipped to its chamfer, so the resize handle lives on this
       unclipped wrapper to stay grabbable beyond the island's edge. -->
  <aside
    class="atl-sidebar"
    :style="{
      width: `${sidebarWidth}px`,
      flexGrow: 0,
      flexBasis: `${sidebarWidth}px`,
      minWidth: `${SIDEBAR_MIN}px`,
      maxWidth: `${SIDEBAR_MAX}px`,
      flexShrink: 0,
    }"
  >
    <div class="atl-island atl-cut-card atl-sidebar-island">
      <div class="atl-sidebar-bar">
        <div class="flex-1 min-w-0">
          <WorkspaceSwitcher />
        </div>

        <div class="atl-sidebar-actions">
          <slot name="header-actions" />
        </div>
      </div>

      <div class="flex-1 min-h-0 overflow-hidden">
        <slot />
      </div>

      <div v-if="$slots.footer" class="atl-sidebar-footer">
        <slot name="footer" />
      </div>
    </div>

    <div
      class="atl-sidebar-resize-handle"
      role="separator"
      aria-label="Resize sidebar"
      aria-orientation="vertical"
      :aria-valuemin="SIDEBAR_MIN"
      :aria-valuemax="SIDEBAR_MAX"
      :aria-valuenow="sidebarWidth"
      tabindex="0"
      @pointerdown="onPointerDown"
      @keydown="onSeparatorKeydown"
    />
  </aside>
</template>

<style scoped>
.atl-sidebar {
  position: relative;
  display: flex;
  height: 100%;
}

.atl-sidebar-island {
  flex: 1;
}

.atl-sidebar-bar {
  display: flex;
  flex: 0 0 var(--shell-sidebar-bar);
  align-items: center;
  gap: 8px;
  height: var(--shell-sidebar-bar);
  padding: 0 8px 0 16px;
}

.atl-sidebar-actions {
  display: flex;
  align-items: center;
  gap: 4px;
}

/* Header actions are raised, chamfered icon buttons whatever the host passes in. */
.atl-sidebar-actions :deep(.atl-gbtn) {
  width: var(--h-button);
  height: var(--h-button);
  padding: 0;
  background: var(--c-secondary);
  color: var(--c-muted);
  clip-path: polygon(
    var(--cut-control) 0,
    100% 0,
    100% calc(100% - var(--cut-control)),
    calc(100% - var(--cut-control)) 100%,
    0 100%,
    0 var(--cut-control)
  );
}

.atl-sidebar-actions :deep(.atl-gbtn:hover) {
  background: var(--c-secondary-hover);
  color: var(--c-strong);
}

.atl-sidebar-footer {
  display: flex;
  flex: 0 0 auto;
  align-items: center;
  min-height: var(--shell-sidebar-bar);
  padding: 0 8px;
}

.atl-sidebar-resize-handle {
  position: absolute;
  top: 0;
  right: calc(var(--shell-gap) / -2 - 4px);
  bottom: 0;
  z-index: 1;
  width: 8px;
  cursor: col-resize;
  touch-action: none;
}

.atl-sidebar-resize-handle:focus-visible {
  outline: 2px solid var(--c-primary);
  outline-offset: -2px;
}
</style>
