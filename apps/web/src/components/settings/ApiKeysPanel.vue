<script setup lang="ts">
import { computed, onMounted, reactive, ref } from 'vue';
import { z } from 'zod';
import ExpandableRow from '@/components/settings/ExpandableRow.vue';
import PanelHeader from '@/components/settings/PanelHeader.vue';
import RowAction from '@/components/settings/RowAction.vue';
import ScopeGrid, { ALL_SCOPES } from '@/components/settings/ScopeGrid.vue';
import SettingsTable from '@/components/settings/SettingsTable.vue';
import WorkspaceAccessEditor, {
  assignEach,
  type RoleOption,
} from '@/components/settings/WorkspaceAccessEditor.vue';
import EmptyState from '@/components/states/EmptyState.vue';
import AgentBadge from '@/components/ui/AgentBadge.vue';
import Btn from '@/components/ui/Btn.vue';
import ConfirmDialog from '@/components/ui/ConfirmDialog.vue';
import DatePicker from '@/components/ui/DatePicker.vue';
import Dropdown, { type DropdownOption } from '@/components/ui/Dropdown.vue';
import FormField from '@/components/ui/FormField.vue';
import Icon from '@/components/ui/Icon.vue';
import SecretReveal from '@/components/ui/SecretReveal.vue';
import ToggleSwitch from '@/components/ui/ToggleSwitch.vue';
import { useCopyToClipboard } from '@/composables/useCopyToClipboard';
import { useLoadingMap } from '@/composables/useLoadingMap';
import { formatDate } from '@/lib/format';
import { grantRoleOptions } from '@/lib/grantRoles';
import { validateForm } from '@/lib/validation';
import {
  type ApiKeyCreated,
  type ApiKeyDto,
  type ApiKeyGrantDto,
  type ApiKeyScope,
  useApiKeysStore,
} from '@/stores/apiKeys';
import { useUiStore } from '@/stores/ui';
import { useWorkspaceStore } from '@/stores/workspace';

const keysStore = useApiKeysStore();
const ui = useUiStore();
const wsStore = useWorkspaceStore();
const { copy } = useCopyToClipboard();

type Mode = 'list' | 'new' | 'secret';
const mode = ref<Mode>('list');

type KeyType = 'agent' | 'cli' | 'bot' | 'integration';
const KEY_TYPES: { value: KeyType; label: string }[] = [
  { value: 'agent', label: 'Agent' },
  { value: 'cli', label: 'CLI' },
  { value: 'bot', label: 'Bot' },
  { value: 'integration', label: 'Integration' },
];

const keyTypeOptions: DropdownOption[] = KEY_TYPES.map((t) => ({ value: t.value, label: t.label }));

const form = reactive({ name: '', type: 'agent' as KeyType, expires: '' });
const newScopes = ref<ApiKeyScope[]>([]);
const formErrors = reactive<{ name: string | null }>({ name: null });
const saving = ref(false);

const created = ref<ApiKeyCreated | null>(null);

const revokeTarget = ref<{ id: string; name: string } | null>(null);

const revokeDetail = computed(() => {
  const target = revokeTarget.value;
  if (target === null) return undefined;
  return `${target.name} · ${target.id.slice(0, 8)}...`;
});

const nameSchema = z.object({ name: z.string().trim().min(1, 'Name is required') });

function typeLabel(t: string): string {
  return KEY_TYPES.find((k) => k.value === t)?.label ?? t.toUpperCase();
}

/**
 * "Expires on day D" keeps the key valid through the end of that calendar day
 * in the user's local timezone — the day the picker displays. The submitted
 * instant is that local end-of-day, converted to UTC.
 */
function expiresAtIso(day: string): string {
  return new Date(`${day}T23:59:59.999`).toISOString();
}

onMounted(() => {
  keysStore.loadKeys();
  wsStore.loadAdminWorkspaces();
});

function startNew(): void {
  form.name = '';
  form.type = 'agent';
  form.expires = '';
  newScopes.value = [];
  formErrors.name = null;
  mode.value = 'new';
}

function cancelNew(): void {
  mode.value = 'list';
}

async function submitNew(): Promise<void> {
  formErrors.name = null;

  const result = validateForm(nameSchema, { name: form.name });
  if (!result.ok) {
    formErrors.name = result.errors.name ?? null;
    return;
  }

  const expiresAt = form.expires === '' ? null : expiresAtIso(form.expires);

  saving.value = true;
  const res = await keysStore.createKey({
    name: result.data.name,
    type: form.type,
    expires_at: expiresAt,
    scopes: newScopes.value,
    initial_grant: null,
  });
  saving.value = false;

  if (res === null) {
    if (keysStore.error) ui.showBanner(keysStore.error, 'error');
    return;
  }

  created.value = res;
  mode.value = 'secret';
}

async function doneSecret(): Promise<void> {
  created.value = null;
  mode.value = 'list';
  await keysStore.loadKeys();
}

async function confirmRevoke(): Promise<void> {
  const target = revokeTarget.value;
  revokeTarget.value = null;
  if (target === null) return;

  const ok = await keysStore.revokeKey(target.id);
  if (ok) ui.showBanner('API key revoked', 'success');
  else if (keysStore.error) ui.showBanner(keysStore.error, 'error');
}

// ---------------------------------------------------------------------------
// Per-key grants section
// ---------------------------------------------------------------------------

const expandedKeyId = ref<string | null>(null);
const keyGrants = ref<Record<string, ApiKeyGrantDto[]>>({});
const grantsLoading = useLoadingMap();

// Per-key working copy of the capability grid, seeded from the key's stored
// scopes when its row expands. Saving PATCHes this as the full replacement set.
const scopeEdits = ref<Record<string, ApiKeyScope[]>>({});
const scopesPending = ref<Record<string, boolean>>({});

async function saveScopes(key: ApiKeyDto): Promise<void> {
  if (scopesPending.value[key.id] === true) return;

  const selected = scopeEdits.value[key.id] ?? [];

  scopesPending.value = { ...scopesPending.value, [key.id]: true };

  const ok = await keysStore.setKeyScopes(key.id, selected);

  scopesPending.value = { ...scopesPending.value, [key.id]: false };

  if (ok) ui.showBanner('Capabilities updated', 'success');
  else if (keysStore.error) ui.showBanner(keysStore.error, 'error');
}

// Agents are capped at editor — the Admin role is never offered for a key.
const wsAccessOptions: RoleOption[] = grantRoleOptions('api_key');

function toggleExpand(keyId: string): void {
  if (expandedKeyId.value === keyId) {
    expandedKeyId.value = null;
    return;
  }

  expandedKeyId.value = keyId;

  const key = keysStore.keys.find((k) => k.id === keyId);
  scopeEdits.value = { ...scopeEdits.value, [keyId]: [...(key?.scopes ?? [])] };

  if (keyGrants.value[keyId] === undefined) {
    void loadGrants(keyId);
  }
}

async function loadGrants(keyId: string): Promise<void> {
  grantsLoading.set(keyId, true);

  const grants = await keysStore.loadKeyGrants(keyId);

  grantsLoading.set(keyId, false);

  if (grants !== null) {
    keyGrants.value = { ...keyGrants.value, [keyId]: grants };
  }
}

async function revokeGrant(keyId: string, grantId: string): Promise<void> {
  const ok = await keysStore.revokeKeyGrant(keyId, grantId);

  if (!ok) {
    if (keysStore.error) ui.showBanner(keysStore.error, 'error');
    return;
  }

  await loadGrants(keyId);
}

function grantsFor(keyId: string): ApiKeyGrantDto[] {
  return keyGrants.value[keyId] ?? [];
}

/** `slug -> role` lookup built from the key's workspace-scope grants only. */
function wsRolesFor(keyId: string): Record<string, string> {
  const map: Record<string, string> = {};
  for (const g of grantsFor(keyId)) {
    if (g.resource_kind === 'workspace') map[g.workspace_slug] = g.role;
  }
  return map;
}

/** Sub-resource grants (project/folder/document/board) — shown read-only with a labeled revoke. */
function subResourceGrantsFor(keyId: string): ApiKeyGrantDto[] {
  return grantsFor(keyId).filter((g) => g.resource_kind !== 'workspace');
}

async function onKeyWsAssign(keyId: string, slug: string, role: string): Promise<void> {
  const ok = await keysStore.setKeyWorkspaceRole(keyId, slug, role);

  if (ok) {
    await loadGrants(keyId);
    ui.showBanner('Access updated', 'success');
  } else if (keysStore.error) {
    ui.showBanner(keysStore.error, 'error');
    await loadGrants(keyId);
  }
}

async function onKeyWsAssignMany(keyId: string, slugs: string[], role: string): Promise<void> {
  const failure = await assignEach(
    slugs,
    wsStore.adminWorkspaces,
    (slug) => keysStore.setKeyWorkspaceRole(keyId, slug, role),
    () => keysStore.error,
  );

  await loadGrants(keyId);

  if (failure === null) ui.showBanner('Access updated', 'success');
  else ui.showBanner(failure, 'error');
}

async function onKeyWsRemove(keyId: string, slug: string): Promise<void> {
  const target = grantsFor(keyId).find((g) => g.resource_kind === 'workspace' && g.workspace_slug === slug);
  if (target === undefined) return;

  const ok = await keysStore.revokeKeyGrant(keyId, target.id);

  if (ok) {
    await loadGrants(keyId);
    ui.showBanner('Access removed', 'success');
  } else if (keysStore.error) {
    ui.showBanner(keysStore.error, 'error');
    await loadGrants(keyId);
  }
}

function resourceIcon(kind: string): string {
  const icons: Record<string, string> = {
    workspace: 'building-2',
    project: 'folder',
    folder: 'folder',
    document: 'file-text',
    board: 'layout-dashboard',
  };
  return icons[kind] ?? 'circle';
}

function grantLabel(g: ApiKeyGrantDto): string {
  if (g.resource_kind === 'workspace') return g.resource_label;
  if (g.resource_kind === 'project') return `${g.workspace_slug} / ${g.resource_label}`;
  return `${g.workspace_slug} / ${g.resource_label}`;
}

// ---------------------------------------------------------------------------
// Reach overview, global toggle and copy-id
// ---------------------------------------------------------------------------

const globalPending = ref<Record<string, boolean>>({});
const copiedKeyId = ref<string | null>(null);

function pluralKind(kind: string, count: number): string {
  return count === 1 ? kind : `${kind}s`;
}

/**
 * Terse, human-readable summary of a non-global key's reach, grouped by role and
 * resource kind, e.g. "Editor in 2 workspaces · Viewer in 1 board".
 */
function accessSummary(keyId: string): string {
  const grants = grantsFor(keyId);
  if (grants.length === 0) return 'No workspace access yet';

  const groups = new Map<string, { role: string; kind: string; count: number }>();

  for (const g of grants) {
    const groupKey = `${g.role}|${g.resource_kind}`;
    const existing = groups.get(groupKey);
    if (existing !== undefined) existing.count += 1;
    else groups.set(groupKey, { role: g.role, kind: g.resource_kind, count: 1 });
  }

  const segments: string[] = [];
  for (const { role, kind, count } of groups.values()) {
    const roleLabel = role.charAt(0).toUpperCase() + role.slice(1);
    segments.push(`${roleLabel} in ${count} ${pluralKind(kind, count)}`);
  }

  return segments.join(' · ');
}

async function onToggleGlobal(key: ApiKeyDto): Promise<void> {
  if (globalPending.value[key.id] === true) return;

  globalPending.value = { ...globalPending.value, [key.id]: true };

  const ok = await keysStore.setKeyGlobal(key.id, !key.is_global);

  globalPending.value = { ...globalPending.value, [key.id]: false };

  if (!ok && keysStore.error) ui.showBanner(keysStore.error, 'error');
}

function hasFullAccess(key: ApiKeyDto): boolean {
  return key.is_global && ALL_SCOPES.every((scope) => key.scopes.includes(scope));
}

async function onToggleFullAccess(key: ApiKeyDto): Promise<void> {
  if (globalPending.value[key.id] === true) return;

  const turnOn = !hasFullAccess(key);

  globalPending.value = { ...globalPending.value, [key.id]: true };

  const ok = turnOn
    ? await keysStore.setKeyFullAccess(key.id, [...ALL_SCOPES])
    : await keysStore.setKeyGlobal(key.id, false);

  globalPending.value = { ...globalPending.value, [key.id]: false };

  if (ok && turnOn) scopeEdits.value = { ...scopeEdits.value, [key.id]: [...ALL_SCOPES] };
  else if (!ok && keysStore.error) ui.showBanner(keysStore.error, 'error');
}

async function copyKeyId(id: string): Promise<void> {
  if (!(await copy(id))) return;

  copiedKeyId.value = id;
  setTimeout(() => {
    if (copiedKeyId.value === id) copiedKeyId.value = null;
  }, 1500);
}

function grantedByLabel(g: ApiKeyGrantDto): string | null {
  if (g.granted_by === undefined || g.granted_by === null) return null;
  return g.granted_by.display;
}
</script>

<template>
  <div>
    <!-- Secret shown exactly once -->
    <div v-if="mode === 'secret' && created">
      <PanelHeader title="API keys" subtitle="Let agents and scripts act on your behalf" />

      <SecretReveal :value="created.secret" warning="Copy this now — you won't be able to see it again.">
        <template #caption>
          Secret for key
          <span style="font-family: var(--font-mono); color: var(--c-foreground);">"{{ created.name }}"</span>
        </template>
      </SecretReveal>

      <div class="flex" style="justify-content: flex-end; margin-top: 16px;">
        <Btn variant="secondary" @click="doneSecret">Done</Btn>
      </div>
    </div>

    <!-- New key form -->
    <div v-else-if="mode === 'new'">
      <PanelHeader title="New API key" subtitle="Provisions an identity capped at editor access." />

      <div class="flex flex-col" style="gap: 14px; max-width: 430px;">
        <FormField
          label="Name"
          :model-value="form.name"
          placeholder="ci-deploy"
          mono
          :error="formErrors.name"
          @update:model-value="(v) => { form.name = v; formErrors.name = null; }"
        />

        <FormField label="Type">
          <template #control>
            <Dropdown
              data-new-type
              :options="keyTypeOptions"
              :model-value="form.type"
              @change="(v) => { form.type = v as KeyType; }"
            />
          </template>
        </FormField>

        <FormField label="Expires (optional)" helper="Empty means the key never expires.">
          <template #control>
            <DatePicker v-model="form.expires" placeholder="Never expires" clear-label="Never expires" />
          </template>
        </FormField>

        <FormField label="Capabilities" helper="Leave everything unchecked for read-only access to every area.">
          <template #control>
            <ScopeGrid v-model="newScopes" />
          </template>
        </FormField>
      </div>

      <div class="flex" style="gap: 8px; margin-top: 20px;">
        <Btn variant="primary" :disabled="saving" @click="submitNew">Create key</Btn>
        <Btn variant="secondary" @click="cancelNew">Cancel</Btn>
      </div>
    </div>

    <!-- List / empty -->
    <div v-else>
      <PanelHeader title="API keys" subtitle="Let agents and scripts act on your behalf">
        <template #actions>
          <Btn variant="primary" @click="startNew">
            <Icon name="plus" :size="14" />New key
          </Btn>
        </template>
      </PanelHeader>

      <div v-if="keysStore.loading" style="font-size: var(--fs-base); color: var(--c-muted); padding: 8px;">
        Loading&hellip;
      </div>

      <EmptyState
        v-else-if="keysStore.keys.length === 0"
        compact
        icon="key"
        title="No API keys yet"
        hint="Create a key to let an agent or script act on your behalf. Keys are capped at editor."
      >
        <template #actions>
          <Btn variant="primary" @click="startNew"><Icon name="plus" :size="14" />New key</Btn>
        </template>
      </EmptyState>

      <SettingsTable v-else>
        <template #head>
          <div style="flex: 0 0 26px;"></div>
          <div style="flex: 2;">Name</div>
          <div style="flex: 1;">Type</div>
          <div style="flex: 1.4;">Created</div>
          <div style="flex: 1.4;">Last used</div>
          <div style="flex: 0 0 200px;"></div>
        </template>

        <ExpandableRow
          v-for="k in keysStore.keys"
          :key="k.id"
          :expanded="expandedKeyId === k.id"
          :style="{ height: '40px', '--erow-actions-basis': '200px' }"
          @toggle="toggleExpand(k.id)"
        >
          <template #summary>
            <div style="flex: 0 0 26px;">
              <Icon name="key" :size="15" style="color: var(--c-chart-5);" />
            </div>
            <div class="atl-key-name">{{ k.name }}</div>
            <div style="flex: 1;">
              <AgentBadge :label="typeLabel(k.type).toUpperCase()" />
            </div>
            <div class="atl-key-meta">{{ formatDate(k.created_at, 'Never') }}</div>
            <div class="atl-key-meta" :style="{ color: k.last_used_at ? 'var(--c-foreground)' : 'var(--c-muted)' }">
              {{ formatDate(k.last_used_at, 'Never') }}
            </div>
          </template>

          <template #actions>
            <RowAction tone="danger" data-action="revoke" @click="revokeTarget = { id: k.id, name: k.name }">
              Revoke
            </RowAction>
          </template>

          <template #panel>
            <div class="atl-key-overview">
              <div class="atl-key-id-line">
                <span class="atl-key-id-label">Key ID</span>
                <code class="atl-key-id">{{ k.id }}</code>
                <button
                  type="button"
                  class="atl-copyid"
                  :title="copiedKeyId === k.id ? 'Copied' : 'Copy ID'"
                  @click="copyKeyId(k.id)"
                >
                  <Icon :name="copiedKeyId === k.id ? 'check' : 'copy'" :size="12" />
                  {{ copiedKeyId === k.id ? 'Copied' : 'Copy ID' }}
                </button>
              </div>

              <div class="atl-access-line">
                <span class="atl-access-term">Reach</span>
                <span v-if="k.is_global" class="atl-global-pill">
                  <Icon name="globe" :size="12" />
                  Global — every workspace you can reach (editor)
                </span>
                <span v-else-if="keyGrants[k.id] !== undefined" class="atl-access-summary">
                  {{ accessSummary(k.id) }}
                </span>
              </div>

              <ToggleSwitch
                :model-value="k.is_global"
                :disabled="globalPending[k.id] === true"
                label="Global agent"
                aria-label="Global agent"
                copy="Reaches every workspace you can reach, capped at editor. The agent never exceeds your own permissions."
                @update:model-value="onToggleGlobal(k)"
              />

              <ToggleSwitch
                :model-value="hasFullAccess(k)"
                :disabled="globalPending[k.id] === true"
                label="Full access"
                aria-label="Full access"
                copy="Global reach plus every capability. Still capped at editor. Turning it off removes global reach and keeps the capabilities."
                @update:model-value="onToggleFullAccess(k)"
              />
            </div>

            <div class="atl-manage-block" data-scopes-block>
              <div class="atl-manage-label">Capabilities</div>
              <ScopeGrid
                :model-value="scopeEdits[k.id] ?? []"
                @update:model-value="(v) => { scopeEdits[k.id] = v; }"
              />
              <div class="flex" style="margin-top: 2px;">
                <Btn
                  variant="secondary"
                  data-action="save-scopes"
                  :disabled="scopesPending[k.id] === true"
                  @click="saveScopes(k)"
                >
                  Save capabilities
                </Btn>
              </div>
            </div>

            <div v-if="keyGrants[k.id] === undefined && grantsLoading.isLoading(k.id)" class="atl-grants-loading">
              Loading access&hellip;
            </div>

            <!-- Global keys reach everything via their creator: per-workspace grants are meaningless. -->
            <div v-else-if="k.is_global" class="atl-grants-empty" data-global-note>
              <Icon name="globe" :size="13" style="color: var(--c-muted); flex: 0 0 auto;" />
              <span>
                Global reach — this key already reaches every workspace you can.
                Per-workspace grants aren't needed.
              </span>
            </div>

            <template v-else>
              <div class="atl-manage-block">
                <div class="atl-manage-label">Workspace access</div>
                <WorkspaceAccessEditor
                  :workspaces="wsStore.adminWorkspaces"
                  :roles="wsRolesFor(k.id)"
                  :options="wsAccessOptions"
                  @assign="(slug, role) => onKeyWsAssign(k.id, slug, role)"
                  @assign-many="(slugs, role) => onKeyWsAssignMany(k.id, slugs, role)"
                  @remove="(slug) => onKeyWsRemove(k.id, slug)"
                />
              </div>

              <!-- Sub-resource grants the key already holds — preserved here so they aren't lost. -->
              <div v-if="subResourceGrantsFor(k.id).length > 0" class="atl-manage-block">
                <div class="atl-manage-label">Other access</div>
                <div class="atl-grants-list">
                  <div
                    v-for="g in subResourceGrantsFor(k.id)"
                    :key="g.id"
                    class="atl-grant-row"
                  >
                    <Icon :name="resourceIcon(g.resource_kind)" :size="13" style="color: var(--c-muted); flex: 0 0 auto;" />
                    <div class="atl-grant-main">
                      <span class="atl-grant-label">{{ grantLabel(g) }}</span>
                      <span v-if="grantedByLabel(g) !== null" class="atl-grant-by">
                        granted by {{ grantedByLabel(g) }}
                        <AgentBadge
                          v-if="g.granted_by?.principal_type === 'api_key'"
                          label="AGENT"
                        />
                      </span>
                    </div>
                    <span class="atl-grant-role">{{ g.role }}</span>
                    <RowAction tone="danger" @click="revokeGrant(k.id, g.id)">Revoke</RowAction>
                  </div>
                </div>
              </div>
            </template>
          </template>
        </ExpandableRow>
      </SettingsTable>

      <div class="atl-keys-helper">
        <Icon name="sparkles" :size="13" style="color: var(--c-chart-5);" />
        <span>Keys are account-level and workspace-independent — grant them access per workspace.</span>
      </div>
    </div>

    <ConfirmDialog
      :open="revokeTarget !== null"
      tone="danger"
      title="Revoke this API key?"
      message="The key stops working immediately. Any agent or script still using it loses access at once."
      :detail="revokeDetail"
      detail-icon="key"
      note="This can't be undone — you'll need to issue a new key and update anything that relied on it."
      confirm-label="Revoke key"
      confirm-icon="trash-2"
      @confirm="confirmRevoke"
      @cancel="revokeTarget = null"
    />
  </div>
</template>

<style scoped>
.atl-key-name {
  flex: 2;
  font-size: var(--fs-base);
  font-family: var(--font-mono);
  color: var(--c-foreground);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.atl-key-meta {
  flex: 1.4;
  font-size: var(--fs-sm);
  color: var(--c-muted);
}

.atl-key-overview {
  display: flex;
  flex-direction: column;
  gap: 10px;
  padding-bottom: 10px;
  margin-bottom: 8px;
  border-bottom: 1px solid var(--c-border);
}

.atl-key-id-line {
  display: flex;
  align-items: center;
  gap: 8px;
}

.atl-key-id-label {
  font-size: var(--fs-label);
  font-weight: var(--fw-label);
  letter-spacing: var(--ls-label);
  font-stretch: var(--stretch-display);
  text-transform: uppercase;
  color: var(--c-muted);
  flex: 0 0 auto;
}

.atl-key-id {
  flex: 1;
  min-width: 0;
  font-family: var(--font-mono);
  font-size: var(--fs-xs);
  color: var(--c-muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.atl-copyid {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  flex: 0 0 auto;
  height: 22px;
  padding: 0 8px;
  border: 1px solid var(--c-border);
  background: transparent;
  color: var(--c-muted);
  font-size: var(--fs-xs);
  cursor: pointer;
}

.atl-copyid:hover {
  background: var(--c-raised);
  color: var(--c-foreground);
}

.atl-access-line {
  display: flex;
  align-items: center;
  gap: 8px;
}

.atl-access-term {
  font-size: var(--fs-label);
  font-weight: var(--fw-label);
  letter-spacing: var(--ls-label);
  font-stretch: var(--stretch-display);
  text-transform: uppercase;
  color: var(--c-muted);
  flex: 0 0 auto;
}

.atl-access-summary {
  font-size: var(--fs-base);
  color: var(--c-foreground);
}

.atl-global-pill {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: var(--fs-xs);
  font-weight: var(--fw-medium);
  color: var(--c-agent);
  background: var(--c-agent-bg);
  border: 1px solid var(--c-agent-border);
  padding: 2px 8px;
}

.atl-grants-loading {
  font-size: var(--fs-sm);
  color: var(--c-muted);
  padding: 6px 0;
}

.atl-manage-block {
  display: flex;
  flex-direction: column;
  gap: 8px;
  margin-top: 12px;
}

.atl-manage-label {
  font-size: var(--fs-label);
  font-weight: var(--fw-label);
  letter-spacing: var(--ls-label);
  font-stretch: var(--stretch-display);
  text-transform: uppercase;
  color: var(--c-muted);
}

.atl-grants-empty {
  display: flex;
  align-items: center;
  gap: 7px;
  font-size: var(--fs-sm);
  color: var(--c-muted);
  padding: 4px 0;
}

.atl-grants-list {
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.atl-grant-row {
  display: flex;
  align-items: center;
  gap: 7px;
  min-height: 28px;
  padding: 4px 6px;
}

.atl-grant-row:hover {
  background: var(--c-raised);
}

.atl-grant-main {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 1px;
}

.atl-grant-label {
  font-size: var(--fs-base);
  color: var(--c-foreground);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.atl-grant-by {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: var(--fs-xs);
  color: var(--c-muted);
}

.atl-grant-role {
  font-size: var(--fs-label);
  font-weight: var(--fw-semibold);
  color: var(--c-muted);
  font-family: var(--font-mono);
  text-transform: uppercase;
  letter-spacing: var(--ls-label);
  padding: 2px 6px;
  border: 1px solid var(--c-border);
}

.atl-keys-helper {
  display: flex;
  align-items: center;
  gap: 7px;
  margin-top: 12px;
  font-size: var(--fs-sm);
  color: var(--c-muted);
}
</style>
