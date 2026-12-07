<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import { useRoute, useRouter } from 'vue-router';
import AboutPanel from '@/components/settings/AboutPanel.vue';
import AccountPanel from '@/components/settings/AccountPanel.vue';
import ActivityPanel from '@/components/settings/ActivityPanel.vue';
import AdminWorkspacesPanel from '@/components/settings/AdminWorkspacesPanel.vue';
import ApiKeysPanel from '@/components/settings/ApiKeysPanel.vue';
import AppSettingsPanel from '@/components/settings/AppSettingsPanel.vue';
import GroupsPanel from '@/components/settings/GroupsPanel.vue';
import MembersPanel from '@/components/settings/MembersPanel.vue';
import PlatformAuditPanel from '@/components/settings/PlatformAuditPanel.vue';
import PlatformStatusTemplatesPanel from '@/components/settings/PlatformStatusTemplatesPanel.vue';
import ProjectsPanel from '@/components/settings/ProjectsPanel.vue';
import StatusesPanel from '@/components/settings/StatusesPanel.vue';
import StatusTemplatesPanel from '@/components/settings/StatusTemplatesPanel.vue';
import TagsPanel from '@/components/settings/TagsPanel.vue';
import TrashPanel from '@/components/settings/TrashPanel.vue';
import UsersPanel from '@/components/settings/UsersPanel.vue';
import WebhooksPanel from '@/components/settings/WebhooksPanel.vue';
import WorkspaceAuditPanel from '@/components/settings/WorkspaceAuditPanel.vue';
import WorkspaceGeneralPanel from '@/components/settings/WorkspaceGeneralPanel.vue';
import Icon from '@/components/ui/Icon.vue';
import { getPlatformTransport } from '@/platform/transport';
import { useDiscoveryStore } from '@/stores/discovery';
import { useWorkspaceStore } from '@/stores/workspace';
import AppShell from '@/views/AppShell.vue';

// Section slugs are the contract between the URL (/settings/:section) and the
// panels. Adding a section means extending this union, adding one nav entry to
// the right group below, and adding one panel branch in the template.
export type SettingsSection =
  | 'account'
  | 'keys'
  | 'general'
  | 'statuses'
  | 'default-statuses'
  | 'tags'
  | 'projects'
  | 'members'
  | 'groups'
  | 'activity'
  | 'audit'
  | 'users'
  | 'workspaces'
  | 'webhooks'
  | 'platform-audit'
  | 'platform-statuses'
  | 'trash'
  | 'about'
  | 'app';

const DEFAULT_SECTION: SettingsSection = 'account';
const SETTINGS_SECTIONS = new Set<SettingsSection>([
  'account',
  'keys',
  'general',
  'statuses',
  'default-statuses',
  'tags',
  'projects',
  'members',
  'groups',
  'activity',
  'audit',
  'users',
  'workspaces',
  'webhooks',
  'platform-audit',
  'platform-statuses',
  'trash',
  'about',
  'app',
]);
const MEMBERSHIP_GATED_SECTIONS = new Set<SettingsSection>(['groups', 'audit']);

const route = useRoute();
const router = useRouter();
const discovery = useDiscoveryStore();
const wsStore = useWorkspaceStore();
const transport = getPlatformTransport();
const readyWorkspaceSlug = ref(
  wsStore.activeWorkspaceSlug !== null && wsStore.members.length > 0 ? wsStore.activeWorkspaceSlug : null,
);
let membershipRequestGeneration = 0;
let isFirstMembershipCheck = true;

interface NavEntry {
  section: SettingsSection;
  icon: string;
  label: string;
  // Root-only entries are hidden for non-root users and resolve to the default
  // section if reached directly via the URL.
  rootOnly?: boolean;
}

interface NavGroup {
  label: string;
  entries: NavEntry[];
}

// Sourced from `discover`'s server-derived flag (`is_root || is_system_admin`,
// E11-S8 design D4) instead of reading the client-side flags directly — one
// admin gate, not two (design D6).
const isAdmin = computed(() => discovery.admin);

// The workspace security log (audit) 403s for plain members, so it is only
// shown to a workspace owner/admin or to a global admin (root / system admin).
// A global admin may have no membership in this workspace, hence the isAdmin arm.
const canSeeAudit = computed(
  () => isAdmin.value || wsStore.myWorkspaceRole === 'owner' || wsStore.myWorkspaceRole === 'admin',
);

// Group management is WorkspaceOwnerOrAdmin (+ break-glass superadmin) server-side;
// plain members get no entry and resolve to the default section if they URL in.
const canManageGroups = computed(
  () => isAdmin.value || wsStore.myWorkspaceRole === 'owner' || wsStore.myWorkspaceRole === 'admin',
);

// Nav structure. Adding a future WORKSPACE group (general/statuses/tags) or a
// workspaces entry under ADMINISTRATION is a one-liner here plus the matching
// panel branch in the template — kept deliberately declarative for F-PANELS.
const navGroups = computed<NavGroup[]>(() => {
  const workspaceEntries: NavEntry[] = [
    { section: 'general', icon: 'settings', label: 'General' },
    { section: 'statuses', icon: 'kanban', label: 'Statuses' },
    { section: 'default-statuses', icon: 'kanban', label: 'Default statuses' },
    { section: 'tags', icon: 'tag', label: 'Tags' },
    { section: 'projects', icon: 'folder', label: 'Projects' },
    { section: 'members', icon: 'users', label: 'Members' },
    { section: 'activity', icon: 'history', label: 'Activity' },
  ];

  if (canManageGroups.value) {
    workspaceEntries.splice(6, 0, { section: 'groups', icon: 'users', label: 'Groups' });
  }

  if (canSeeAudit.value) {
    workspaceEntries.push({ section: 'audit', icon: 'shield', label: 'Security log' });
  }

  const groups: NavGroup[] = [
    {
      label: 'Account',
      entries: [
        { section: 'account', icon: 'user', label: 'Account' },
        { section: 'keys', icon: 'key', label: 'API keys' },
      ],
    },
    {
      label: 'Workspace',
      entries: workspaceEntries,
    },
  ];

  if (isAdmin.value) {
    groups.push({
      label: 'Administration',
      entries: [
        { section: 'webhooks', icon: 'webhook', label: 'Webhooks & Events', rootOnly: true },
        { section: 'users', icon: 'users', label: 'Users', rootOnly: true },
        { section: 'workspaces', icon: 'layers', label: 'Workspaces', rootOnly: true },
        { section: 'platform-statuses', icon: 'kanban', label: 'Default statuses', rootOnly: true },
        { section: 'trash', icon: 'trash-2', label: 'Trash', rootOnly: true },
        { section: 'platform-audit', icon: 'shield-alert', label: 'Platform audit', rootOnly: true },
        { section: 'about', icon: 'info', label: 'About', rootOnly: true },
      ],
    });
  }

  if (transport.isDesktop) {
    groups.push({
      label: 'Desktop',
      entries: [{ section: 'app', icon: 'app-window', label: 'App settings' }],
    });
  }

  return groups;
});

const visibleSections = computed<Set<SettingsSection>>(
  () => new Set(navGroups.value.flatMap((group) => group.entries.map((entry) => entry.section))),
);

const rawSection = computed(() => {
  const value = route.params.section;
  return typeof value === 'string' ? value : '';
});

const isWorkspaceReady = computed(
  () => readyWorkspaceSlug.value !== null && readyWorkspaceSlug.value === wsStore.activeWorkspaceSlug,
);

// Resolve the URL section to a section the current user is allowed to see.
// Unknown, missing, or root-only-for-a-non-root section -> default (account).
const activeSection = computed<SettingsSection>(() => {
  const candidate = rawSection.value as SettingsSection;

  if (!SETTINGS_SECTIONS.has(candidate)) return DEFAULT_SECTION;
  if (MEMBERSHIP_GATED_SECTIONS.has(candidate) && !isWorkspaceReady.value) return candidate;

  return visibleSections.value.has(candidate) ? candidate : DEFAULT_SECTION;
});

function selectSection(section: SettingsSection): void {
  router.push({ name: 'settings', params: { section } });
}

watch(
  () => wsStore.activeWorkspaceSlug,
  async (workspaceSlug) => {
    const preserveInitialReadyState = isFirstMembershipCheck && wsStore.members.length > 0;
    isFirstMembershipCheck = false;
    if (preserveInitialReadyState) return;

    const requestGeneration = ++membershipRequestGeneration;
    readyWorkspaceSlug.value = null;
    if (workspaceSlug === null) return;

    await wsStore.loadMembers(workspaceSlug);
    if (requestGeneration === membershipRequestGeneration && wsStore.activeWorkspaceSlug === workspaceSlug) {
      readyWorkspaceSlug.value = workspaceSlug;
    }
  },
  { immediate: true },
);

// Keep the URL honest: a missing or unresolved section is normalised to the
// section actually rendered, so /settings and /settings/<unknown> land on
// /settings/account without leaving a stale slug in the address bar.
watch(
  [rawSection, activeSection],
  ([raw, active]) => {
    if (raw !== active) router.replace({ name: 'settings', params: { section: active } });
  },
  { immediate: true },
);
</script>

<template>
  <AppShell sidebar-title="Settings" sidebar-icon="settings" mobile-detail>
    <template #sidebar>
      <nav class="atl-settings-nav" aria-label="Settings sections">
        <div v-for="group in navGroups" :key="group.label" class="atl-settings-group">
          <div class="atl-settings-group-label">{{ group.label }}</div>
          <button
            v-for="entry in group.entries"
            :key="entry.section"
            type="button"
            class="atl-navitem"
            :class="{ on: activeSection === entry.section }"
            :data-settings-row="entry.section"
            @click="selectSection(entry.section)"
          >
            <Icon
              :name="entry.icon"
              :size="15"
              :style="{
                color: activeSection === entry.section ? 'var(--c-primary)' : 'var(--c-muted)',
                flex: '0 0 auto',
              }"
            />
            <span style="flex: 1; text-align: left;">{{ entry.label }}</span>
          </button>
        </div>
      </nav>
    </template>

    <div class="atl-settings-content">
      <AccountPanel v-if="activeSection === 'account'" />
      <ApiKeysPanel v-else-if="activeSection === 'keys'" />
      <WorkspaceGeneralPanel v-else-if="isWorkspaceReady && activeSection === 'general'" />
      <StatusesPanel v-else-if="isWorkspaceReady && activeSection === 'statuses'" />
      <StatusTemplatesPanel v-else-if="isWorkspaceReady && activeSection === 'default-statuses'" />
      <TagsPanel v-else-if="isWorkspaceReady && activeSection === 'tags'" />
      <ProjectsPanel v-else-if="isWorkspaceReady && activeSection === 'projects'" />
      <MembersPanel v-else-if="isWorkspaceReady && activeSection === 'members'" />
      <GroupsPanel v-else-if="isWorkspaceReady && activeSection === 'groups'" />
      <ActivityPanel v-else-if="isWorkspaceReady && activeSection === 'activity'" />
      <WorkspaceAuditPanel v-else-if="isWorkspaceReady && activeSection === 'audit'" />
      <UsersPanel v-else-if="activeSection === 'users'" />
      <AdminWorkspacesPanel v-else-if="activeSection === 'workspaces'" />
      <PlatformStatusTemplatesPanel v-else-if="activeSection === 'platform-statuses'" />
       <PlatformAuditPanel v-else-if="activeSection === 'platform-audit'" />
       <TrashPanel v-else-if="activeSection === 'trash'" />
      <WebhooksPanel v-else-if="isWorkspaceReady && activeSection === 'webhooks'" />
      <AboutPanel v-else-if="activeSection === 'about'" />
      <AppSettingsPanel v-else-if="activeSection === 'app'" />
    </div>
  </AppShell>
</template>

<style scoped>
.atl-settings-nav {
  display: flex;
  flex-direction: column;
  gap: 4px;
  padding: 0 0 6px;
}

.atl-settings-group {
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.atl-settings-group-label {
  padding: 8px 16px 6px;
  font-stretch: var(--stretch-display);
  font-size: var(--fs-label-sm);
  font-weight: var(--fw-label);
  letter-spacing: var(--ls-label);
  line-height: 1.2;
  text-transform: uppercase;
  color: var(--c-muted);
}

.atl-navitem {
  position: relative;
  display: flex;
  align-items: center;
  gap: 8px;
  height: var(--h-row);
  padding: 0 16px;
  border: none;
  background: transparent;
  cursor: pointer;
  font-size: var(--fs-sm);
  font-weight: var(--fw-normal);
  color: var(--c-foreground);
}

.atl-navitem:hover {
  background: var(--c-hover);
}

.atl-navitem.on {
  background: var(--c-wash-item);
  color: var(--c-strong);
}

.atl-navitem.on::after {
  content: '';
  position: absolute;
  top: 0;
  bottom: 0;
  left: 0;
  width: var(--bw-emphasis);
  background: var(--c-primary);
}

.atl-settings-content {
  flex: 1;
  min-width: 0;
  overflow: auto;
  padding: 20px 24px;
}
</style>
