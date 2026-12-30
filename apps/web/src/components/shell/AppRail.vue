<script setup lang="ts">
import { computed, ref } from 'vue';
import { useRoute, useRouter } from 'vue-router';
import { runHardRefresh } from '@/cache/cacheRuntime';
import LiveConnectionStatus from '@/components/shell/LiveConnectionStatus.vue';
import Avatar from '@/components/ui/Avatar.vue';
import ConfirmDialog from '@/components/ui/ConfirmDialog.vue';
import Icon from '@/components/ui/Icon.vue';
import Popover from '@/components/ui/Popover.vue';
import {
  type ComposedNavigationEntry,
  composeManifestEntries,
  NAVIGATION_MANIFEST,
} from '@/shell/navigationManifest';
import { useAuthStore } from '@/stores/auth';
import { useDiscoveryStore } from '@/stores/discovery';
import { useUiStore } from '@/stores/ui';
import { useWorkspaceStore } from '@/stores/workspace';

const route = useRoute();
const router = useRouter();
const auth = useAuthStore();
const ui = useUiStore();
const workspace = useWorkspaceStore();
const discovery = useDiscoveryStore();

// The rail composes `NAVIGATION_MANIFEST`'s rail entries against whichever
// provider ids `discovery` currently makes available (E11-S8 design D6, PR4
// composer) — never a static list. An empty/failed discover simply composes
// to an empty rail rather than crashing.
const items = computed<ComposedNavigationEntry[]>(() =>
  composeManifestEntries(NAVIGATION_MANIFEST, discovery.availableProviderIds, 'rail'),
);

const showNavigationError = computed(() => items.value.length === 0 && discovery.error !== null);

function isActive(item: ComposedNavigationEntry) {
  const activeRoutes = item.activeRoutes ?? [item.routeName];
  return typeof route.name === 'string' && activeRoutes.includes(route.name);
}

function navigate(item: ComposedNavigationEntry) {
  router.push({ name: item.routeName });
}

function openSettings() {
  router.push({ name: 'settings', params: { section: 'account' } });
}

async function handleLogout() {
  await auth.logout();
  router.push({ name: 'login' });
}

const userInitials = computed(() => {
  const name = auth.user?.username ?? '?';
  return name.slice(0, 2).toUpperCase();
});

const activeWorkspace = computed(() =>
  workspace.workspaces.find((w) => w.slug === workspace.activeWorkspaceSlug),
);
const sidebarToggleLabel = computed(() => (ui.sidebarCollapsed ? 'Expand sidebar' : 'Collapse sidebar'));

const hardRefreshOpen = ref(false);
const hardRefreshPending = ref(false);

function requestHardRefresh(): void {
  hardRefreshOpen.value = true;
}

async function confirmHardRefresh(): Promise<void> {
  if (hardRefreshPending.value) return;

  const workspaceId = activeWorkspace.value?.id;
  if (workspaceId === undefined) return;

  hardRefreshPending.value = true;
  try {
    const refreshed = await runHardRefresh(workspaceId, async () => {
      router.go(0);
    });
    if (!refreshed) {
      ui.showBanner('Could not refresh cached data. Try again.', 'error');
      return;
    }

    hardRefreshOpen.value = false;
  } catch {
    ui.showBanner('Could not refresh cached data. Try again.', 'error');
  } finally {
    hardRefreshPending.value = false;
  }
}
</script>

<template>
  <nav class="atl-rail" aria-label="App navigation">
    <div class="atl-rail-btn atl-cut-input atl-rail-logo" title="Atlas">
      <Icon name="atlas-glyph" :size="20" :stroke-width="1.9" />
    </div>

    <button
      type="button"
      :title="sidebarToggleLabel"
      :aria-label="sidebarToggleLabel"
      class="atl-rail-btn atl-cut-input atl-edge-focus"
      @click="ui.toggleSidebar()"
    >
      <Icon name="panel-left" :size="18" />
    </button>

    <button
      v-for="item in items"
      :key="item.id"
      type="button"
      :title="item.label"
      :aria-label="item.label"
      :aria-current="isActive(item) ? 'page' : undefined"
      class="atl-rail-btn atl-cut-input atl-edge-focus"
      :class="{ on: isActive(item) }"
      @click="navigate(item)"
    >
      <Icon :name="item.icon" :size="18" :stroke-width="isActive(item) ? 2 : 1.8" />
    </button>

    <button
      v-if="showNavigationError"
      type="button"
      :title="discovery.error ?? 'Navigation unavailable'"
      aria-label="Retry loading navigation"
      class="atl-rail-btn atl-cut-input atl-edge-focus danger"
      @click="discovery.retry()"
    >
      <Icon name="alert-triangle" :size="18" />
    </button>

    <button
      type="button"
      title="Settings"
      aria-label="Settings"
      class="atl-rail-btn atl-cut-input atl-edge-focus"
      :class="{ on: route.name === 'settings' }"
      :aria-current="route.name === 'settings' ? 'page' : undefined"
      @click="openSettings()"
    >
      <Icon name="settings" :size="18" />
    </button>

    <div class="atl-rail-spacer" />

    <LiveConnectionStatus v-if="workspace.activeWorkspaceSlug" :ws="workspace.activeWorkspaceSlug" variant="dot" />

    <Popover placement="right-end">
      <template #trigger="{ open, toggle }">
        <button
          type="button"
          title="Account"
          aria-label="Account"
          :aria-expanded="open"
          class="atl-rail-account"
          @click="toggle"
        >
          <Avatar :name="userInitials" :size="24" :agent="auth.apiKeyWarning" />
        </button>
      </template>

      <template #default="{ close }">
        <div class="atl-account-content">
          <div class="atl-account-id">
            <div class="atl-account-name">{{ auth.user?.username ?? 'Account' }}</div>
            <div class="atl-account-sub">Signed in</div>
          </div>
          <div class="atl-account-sep" aria-hidden="true" />
          <button type="button" role="menuitem" class="atl-account-item" @click="openSettings(), close()">
            <Icon name="settings" :size="14" />
            Settings
          </button>
          <button type="button" role="menuitem" class="atl-account-item" data-action="hard-refresh" @click="requestHardRefresh(), close()">
            <Icon name="refresh-cw" :size="14" />
            Refresh data
          </button>
          <button type="button" role="menuitem" class="atl-account-item danger" @click="handleLogout(), close()">
            <Icon name="log-out" :size="14" />
            Log out
          </button>
        </div>
      </template>
    </Popover>

    <ConfirmDialog
      :open="hardRefreshOpen"
      title="Refresh cached data?"
      message="Saved data for this workspace will be removed before the current route reloads."
      confirm-label="Refresh data"
      confirm-icon="refresh-cw"
      tone="warning"
      @cancel="hardRefreshOpen = false"
      @confirm="confirmHardRefresh"
    />
  </nav>
</template>

<style scoped>
.atl-rail {
  display: flex;
  flex: 0 0 var(--shell-rail);
  flex-direction: column;
  align-items: center;
  gap: 6px;
  width: var(--shell-rail);
  height: 100%;
  padding: 4px 0 8px;
}

.atl-rail-btn {
  display: grid;
  flex: none;
  place-items: center;
  width: var(--shell-rail-button);
  height: var(--shell-rail-button);
  border: none;
  background-color: transparent;
  color: var(--c-muted);
  cursor: pointer;
}

.atl-rail-btn:hover {
  background-color: var(--c-hover);
  color: var(--c-strong);
}

.atl-rail-btn.on {
  background-color: var(--c-wash-item);
  color: var(--c-primary);
}

.atl-rail-btn.danger {
  color: var(--c-danger);
}

.atl-rail-logo {
  color: var(--c-primary);
  cursor: default;
}

.atl-rail-logo:hover {
  background-color: transparent;
  color: var(--c-primary);
}

.atl-rail-spacer {
  flex: 1;
}

.atl-rail-account {
  display: block;
  padding: 0;
  border: none;
  background: transparent;
  cursor: pointer;
}

.atl-account-content {
  min-width: 180px;
  padding: 5px;
}

.atl-account-id {
  padding: 6px 8px 7px;
}

.atl-account-name {
  font-size: var(--fs-sm);
  font-weight: var(--fw-semibold);
  color: var(--c-foreground);
}

.atl-account-sub {
  font-size: var(--fs-xs);
  color: var(--c-muted);
}

.atl-account-sep {
  height: 1px;
  margin: 4px 0;
  background: var(--c-border);
}

.atl-account-item {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
  padding: 7px 8px;
  border: none;
  border-radius: var(--r-sm);
  background: transparent;
  cursor: pointer;
  font-size: var(--fs-sm);
  color: var(--c-foreground);
  text-align: left;
}

.atl-account-item:hover {
  background: var(--c-hover);
}

.atl-account-item.on {
  color: var(--c-primary);
  font-weight: var(--fw-semibold);
}

.atl-account-item.danger {
  color: var(--c-danger);
}
</style>
